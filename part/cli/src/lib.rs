pub mod agent_commands;
pub mod approval_commands;
pub mod artifact_commands;
pub mod attach_commands;
pub mod audit_commands;
pub mod bench_commands;
pub mod chat;
pub mod checklist_commands;
pub mod codemod_commands;
pub mod config_commands;
pub mod conflict_commands;
pub mod container_commands;
pub mod dashboard;
pub mod dashboard_serve;
pub mod db_commands;
pub mod docs_commands;
pub mod docs_site;
pub mod doctor;
pub mod env_commands;
pub mod eval_commands;
pub mod explain_commands;
pub mod extension_commands;
pub mod fix_last_commands;
pub mod http_commands;
pub mod init_commands;
pub mod init_wizard;
pub mod local_commands;
pub mod logging;
pub mod man;
pub mod marketplace_author;
pub mod marketplace_commands;
pub mod marketplace_install;
pub mod mcp_commands;
pub mod mock_commands;
pub mod multi_commands;
pub mod notify;
pub mod perf_commands;
pub mod provider_commands;
pub mod replay_commands;
pub mod run;
pub mod safeguard_commands;
pub mod snippet_commands;
pub mod swarm_commands;
pub mod sync_commands;
pub mod sync_hub;
pub mod team_commands;
pub mod telemetry_commands;
pub mod test_commands;
pub mod testgen_commands;
pub mod tools_commands;
pub mod watch_commands;
pub mod workspace_commands;

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::{Args, CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use tipple_config::Config;
use tipple_provider::{known_providers, static_catalog, ProviderCatalog};

use crate::run::{
    apply_agent_instructions, apply_agent_tools, loop_config, resolve_agent, select_model,
    select_provider, stream_agent_with_history_images, tool_registry_in, with_read_only,
};

#[derive(Parser, Debug)]
#[command(
    name = "tipple",
    about = "Tipple coding agent",
    disable_version_flag = true,
    arg_required_else_help = false
)]
pub struct Cli {
    #[arg(short = 'V', long = "version", help = "Print version")]
    pub version: bool,
    #[arg(
        long,
        global = true,
        help = "Agent to run as: general, plan, explore, testgen, or a custom agent name"
    )]
    pub agent: Option<String>,
    #[arg(
        long,
        global = true,
        help = "Use the offline scripted provider (same as TIPPLETREE_DEMO=1)"
    )]
    pub demo: bool,
    #[arg(
        long,
        global = true,
        help = "Safe mode for untrusted repositories: no network, no package installs, writes confined to the workspace"
    )]
    pub safe: bool,
    #[arg(
        long,
        global = true,
        help = "Colour theme for the TUI: mono, tippletree, dark, light, high-contrast, forest, sunset, or a custom theme from `tipple themes list`"
    )]
    pub theme: Option<String>,
    #[arg(long, help = "Working directory for the TUI workspace")]
    pub cwd: Option<PathBuf>,
    #[arg(
        short = 'i',
        long = "interactive",
        help = "Start the line-based interactive chat"
    )]
    pub interactive: bool,
    #[arg(
        long,
        global = true,
        value_name = "LEVEL",
        help = "File logging level: error, warn, info, debug, or off (default off)"
    )]
    pub log_level: Option<String>,
    #[arg(
        long,
        global = true,
        value_name = "NAME",
        help = "Use a named config profile for this run (overrides project and config selection; `none` disables)"
    )]
    pub profile: Option<String>,
    #[arg(
        long,
        global = true,
        help = "Offline mode: refuse network calls and allow only local model providers"
    )]
    pub offline: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Args, Debug, Default)]
pub struct ChatArgs {
    #[arg(long, help = "Resume a saved session id")]
    pub resume: Option<String>,
    #[arg(short, long, help = "Model to use")]
    pub model: Option<String>,
    #[arg(long, help = "Provider to use")]
    pub provider: Option<String>,
    #[arg(long, help = "Maximum agent turns per message")]
    pub max_turns: Option<usize>,
    #[arg(
        long = "read-only",
        help = "Expose only read-only tools (read, glob, grep) for this session"
    )]
    pub read_only: bool,
}

#[derive(Args, Debug)]
pub struct RunArgs {
    #[arg(help = "Prompt to send")]
    pub prompt: Vec<String>,
    #[arg(short, long, help = "Model to use")]
    pub model: Option<String>,
    #[arg(long, help = "Provider to use")]
    pub provider: Option<String>,
    #[arg(
        long = "fallback-model",
        value_name = "MODEL",
        help = "Model to try after the primary model fails or is rate limited (repeatable)"
    )]
    pub fallback_models: Vec<String>,
    #[arg(long, help = "Working directory for tools")]
    pub cwd: Option<PathBuf>,
    #[arg(long, help = "Maximum agent turns")]
    pub max_turns: Option<usize>,
    #[arg(
        long = "read-only",
        help = "Expose only read-only tools (read, glob, grep) for this session"
    )]
    pub read_only: bool,
    #[arg(
        long,
        value_name = "AGENT",
        help = "Run as a subagent agent type (built-in or custom)"
    )]
    pub subagent: Option<String>,
    #[arg(
        long,
        value_name = "TEAM",
        help = "Run as the orchestrator of a configured agent team"
    )]
    pub team: Option<String>,
    #[arg(long, help = "Emit agent events as JSON lines")]
    pub json: bool,
    #[arg(long, help = "Include raw provider error detail on stderr")]
    pub verbose: bool,
    #[arg(long, help = "Resume a saved session id")]
    pub resume: Option<String>,
    #[arg(
        long,
        help = "With --resume, drop the last N user turn(s) before running"
    )]
    pub rewind: Option<usize>,
    #[arg(long, help = "Run as a bounded autonomous long session")]
    pub long: bool,
    #[arg(
        long,
        value_name = "START",
        help = "Long session start: now, HH:MM, or in 30m"
    )]
    pub start_at: Option<String>,
    #[arg(long, value_name = "SECS", help = "Minimum long session duration")]
    pub min_duration: Option<u64>,
    #[arg(long, value_name = "SECS", help = "Maximum long session duration")]
    pub max_duration: Option<u64>,
    #[arg(long, value_name = "SECS", help = "Long session tick cadence")]
    pub tick_secs: Option<u64>,
    #[arg(long, value_name = "SECS", help = "Long session check-in interval")]
    pub check_in_secs: Option<u64>,
    #[arg(long, value_name = "USD", help = "Per-tick long session budget cap")]
    pub turn_budget: Option<f64>,
    #[arg(long, value_name = "USD", help = "Total long session budget cap")]
    pub total_budget: Option<f64>,
    #[arg(long, value_name = "GOAL", help = "Long session goal")]
    pub goal: Option<String>,
    #[arg(
        long = "image",
        value_name = "PATH",
        help = "Attach an image to the prompt (repeatable)"
    )]
    pub images: Vec<PathBuf>,
    #[arg(
        long = "override-second-opinion",
        value_name = "REASON",
        help = "Override blocking second-opinion findings with a logged reason"
    )]
    pub override_second_opinion: Option<String>,
    #[arg(
        long,
        help = "Open a pull request for the workspace changes after a successful run"
    )]
    pub pr: bool,
}

#[derive(Args, Debug)]
pub struct FixLastArgs {
    #[arg(
        long,
        help = "Print the recorded failure and prompt without calling a model"
    )]
    pub dry_run: bool,
    #[arg(
        long,
        help = "Run the suggested corrected command in the recorded directory"
    )]
    pub run: bool,
    #[arg(long, help = "Emit the explanation and suggestion as JSON")]
    pub json: bool,
    #[arg(short, long, help = "Model to use")]
    pub model: Option<String>,
    #[arg(long, help = "Provider to use")]
    pub provider: Option<String>,
}

#[derive(Args, Debug)]
pub struct ExplainArgs {
    #[arg(help = "Repository directory (defaults to the current directory)")]
    pub path: Option<String>,
    #[arg(
        long,
        help = "Ask the agent a question grounded in the repository overview"
    )]
    pub ask: Option<String>,
    #[arg(long, help = "Print the overview as JSON")]
    pub json: bool,
    #[arg(short, long, help = "Model to use with --ask")]
    pub model: Option<String>,
    #[arg(long, help = "Provider to use with --ask")]
    pub provider: Option<String>,
}

#[derive(Args, Debug)]
pub struct TestgenArgs {
    #[arg(help = "Only consider files whose path contains one of these substrings")]
    pub paths: Vec<String>,
    #[arg(
        long,
        value_name = "N",
        help = "How many lowest-coverage files to target (default 5)"
    )]
    pub top: Option<usize>,
    #[arg(
        long,
        value_name = "PCT",
        help = "Fail when line coverage stays below this percentage"
    )]
    pub target: Option<f64>,
    #[arg(
        long,
        help = "Print the coverage gap plan and prompt without calling a model"
    )]
    pub dry_run: bool,
    #[arg(long, help = "Skip the post-run coverage check")]
    pub no_verify: bool,
    #[arg(short, long, help = "Model to use")]
    pub model: Option<String>,
    #[arg(long, help = "Provider to use")]
    pub provider: Option<String>,
    #[arg(long, help = "Maximum agent turns")]
    pub max_turns: Option<usize>,
}

#[derive(Args, Debug)]
pub struct TestArgs {
    #[command(subcommand)]
    pub action: TestAction,
}

#[derive(Subcommand, Debug)]
pub enum TestAction {
    #[command(about = "Run only the tests that cover the changed files")]
    Affected(TestAffectedArgs),
    #[command(about = "Report uncovered branches in the edited files and loop until covered")]
    Loop(TestLoopArgs),
}

#[derive(Args, Debug)]
pub struct TestAffectedArgs {
    #[arg(
        long,
        value_name = "REF",
        help = "Compare against this git ref instead of the working tree"
    )]
    pub base: Option<String>,
    #[arg(long, help = "Print the selected test targets without running them")]
    pub dry_run: bool,
    #[arg(long, help = "Print the selection and results as JSON")]
    pub json: bool,
    #[arg(long, value_name = "COMMAND", help = "Override the test command")]
    pub test_command: Option<String>,
}

#[derive(Args, Debug)]
pub struct TestLoopArgs {
    #[arg(
        long,
        value_name = "REF",
        help = "Compare against this git ref instead of the working tree"
    )]
    pub base: Option<String>,
    #[arg(
        long,
        value_name = "PCT",
        help = "Stop once overall line coverage reaches this percentage"
    )]
    pub target: Option<f64>,
    #[arg(long, value_name = "N", help = "Maximum loop iterations (default 3)")]
    pub max_iterations: Option<usize>,
    #[arg(
        long,
        value_name = "PATH",
        help = "Files to report gaps for (repeatable, default: changed files)"
    )]
    pub file: Vec<String>,
    #[arg(long, value_name = "COMMAND", help = "Override the coverage command")]
    pub coverage_command: Option<String>,
    #[arg(
        long,
        help = "Report uncovered branches without running the test agent"
    )]
    pub no_agent: bool,
    #[arg(long, help = "Print the loop report as JSON")]
    pub json: bool,
    #[arg(short, long, help = "Model to use for the test agent")]
    pub model: Option<String>,
    #[arg(long, help = "Provider to use for the test agent")]
    pub provider: Option<String>,
}

#[derive(Args, Debug)]
pub struct RecordLastArgs {
    #[arg(long, help = "Exit status of the failed command")]
    pub exit_code: i32,
    #[arg(long, help = "Captured output of the failed command")]
    pub output: Option<String>,
    #[arg(long, help = "Directory the command ran in")]
    pub cwd: Option<String>,
    #[arg(last = true, help = "Failed command and its arguments, after --")]
    pub command: Vec<String>,
}

#[derive(Args, Debug)]
pub struct ChecklistArgs {
    #[arg(help = "Repository directory (defaults to the current directory)")]
    pub path: Option<String>,
    #[arg(long, help = "Print the checklist as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct DbArgs {
    #[command(subcommand)]
    pub action: Option<DbAction>,
}

#[derive(Subcommand, Debug)]
pub enum DbAction {
    #[command(about = "List configured database connections with redacted targets")]
    List {
        #[arg(long, help = "Print the connections as JSON")]
        json: bool,
    },
    #[command(about = "Show tables, columns, and indexes for a database connection")]
    Introspect {
        #[arg(help = "Connection name from [databases] or a sqlite/postgres URL")]
        target: String,
        #[arg(long, help = "Print the schema as JSON")]
        json: bool,
    },
    #[command(about = "Run a read-only SQL query with a row limit")]
    Query {
        #[arg(help = "Connection name from [databases] or a sqlite/postgres URL")]
        target: String,
        #[arg(help = "SQL statement to run")]
        sql: String,
        #[arg(
            long,
            default_value_t = 200,
            help = "Maximum rows to return (max 5000)"
        )]
        max_rows: usize,
        #[arg(
            long,
            default_value = "table",
            help = "Row format: table, json, or csv"
        )]
        format: String,
        #[arg(
            long,
            help = "Allow modifying statements (needs a read-write connection)"
        )]
        write: bool,
        #[arg(
            long,
            default_value_t = 30000,
            help = "Query timeout in milliseconds (max 300000)"
        )]
        timeout_ms: u64,
    },
    #[command(about = "Draft or apply a migration from a desired schema file")]
    Migrate {
        #[arg(help = "Connection name from [databases] or a sqlite/postgres URL")]
        target: String,
        #[arg(long, value_name = "FILE", help = "Desired schema SQL file")]
        schema: PathBuf,
        #[arg(long, help = "Execute the drafted statements")]
        apply: bool,
        #[arg(long, help = "Print the plan as JSON")]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct ApprovalsArgs {
    #[arg(
        long,
        default_value_t = 3,
        help = "Minimum approvals of the same tool and pattern before suggesting a rule"
    )]
    pub threshold: usize,
    #[arg(long, help = "Write the suggested rules into the config")]
    pub apply: bool,
    #[arg(long, help = "Print the telemetry summary and suggestions as JSON")]
    pub json: bool,
    #[arg(long, help = "Delete the recorded approvals log")]
    pub clear: bool,
}

#[derive(Args, Debug)]
pub struct ReviewArgs {
    #[arg(
        long,
        help = "Run the second-opinion review gate on the working-tree diff"
    )]
    pub diff: bool,
    #[arg(
        long,
        value_name = "REASON",
        help = "Override blocking findings with a logged reason"
    )]
    pub override_reason: Option<String>,
    #[arg(
        long,
        help = "Run the multi-bot review fan-out over the working-tree diff"
    )]
    pub bots: bool,
    #[arg(
        long,
        value_name = "NAME",
        help = "Limit the fan-out to the named review bots (repeatable)"
    )]
    pub bot: Vec<String>,
    #[arg(long, help = "Print the merged review bot report as JSON")]
    pub json: bool,
    #[arg(
        long,
        value_name = "NUMBER",
        help = "Post the merged findings as inline comments on a pull request"
    )]
    pub pr: Option<u64>,
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct PrArgs {
    #[command(subcommand)]
    pub action: Option<PrAction>,
    #[command(flatten)]
    pub create: PrCreateArgs,
}

#[derive(Subcommand, Debug)]
pub enum PrAction {
    #[command(about = "Commit, push, and open a pull request")]
    Create(PrCreateArgs),
    #[command(about = "Read review comments, apply suggested fixes, reply, and re-request review")]
    Review(PrReviewArgs),
    #[command(about = "Generate a pull request narrative from the diff and linked issue")]
    Narrative(PrNarrativeArgs),
}

#[derive(Args, Debug, Default)]
pub struct PrNarrativeArgs {
    #[arg(long, help = "Base branch or ref to compare against")]
    pub base: Option<String>,
    #[arg(long, help = "Issue reference to link (for example 12 or TIP-13)")]
    pub issue: Option<String>,
    #[arg(long, help = "Pull request title override")]
    pub title: Option<String>,
    #[arg(long = "verify", help = "Verification step (repeatable)")]
    pub verification: Vec<String>,
    #[arg(short, long, help = "Write the narrative to a file")]
    pub out: Option<PathBuf>,
    #[arg(long, help = "Emit the narrative as JSON")]
    pub json: bool,
}

#[derive(Args, Debug, Default)]
pub struct PrReviewArgs {
    #[arg(help = "Pull request number")]
    pub number: u64,
    #[arg(
        long,
        help = "List the comments that would be addressed without changing anything"
    )]
    pub dry_run: bool,
    #[arg(
        long,
        help = "Apply suggested fixes, reply in-thread, resolve threads, and push"
    )]
    pub apply: bool,
    #[arg(long, help = "Maximum comments to address in one pass")]
    pub max_comments: Option<usize>,
    #[arg(long, help = "Repository in owner/repo form")]
    pub repo: Option<String>,
    #[arg(long, help = "Emit the report as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct IssueArgs {
    #[command(subcommand)]
    pub action: IssueAction,
    #[arg(long, global = true, help = "Issue tracker provider: github or linear")]
    pub provider: Option<String>,
    #[arg(long, global = true, help = "Repository in owner/repo form (GitHub)")]
    pub repo: Option<String>,
    #[arg(long, global = true, help = "Emit the result as JSON")]
    pub json: bool,
}

#[derive(Subcommand, Debug)]
pub enum IssueAction {
    #[command(about = "List or search issues")]
    List {
        #[arg(help = "Search text")]
        query: Vec<String>,
        #[arg(long, help = "Filter state: open, closed, or all")]
        state: Option<String>,
    },
    #[command(about = "Show one issue with comments")]
    Show {
        #[arg(help = "Issue number or identifier")]
        id: String,
    },
    #[command(about = "Create an issue")]
    Create {
        #[arg(help = "Issue title")]
        title: String,
        #[arg(long, help = "Issue body")]
        body: Option<String>,
        #[arg(long = "label", help = "Label to add (repeatable)")]
        labels: Vec<String>,
    },
    #[command(about = "Comment on an issue")]
    Comment {
        #[arg(help = "Issue number or identifier")]
        id: String,
        #[arg(help = "Comment body")]
        text: Vec<String>,
    },
    #[command(about = "Close an issue")]
    Close {
        #[arg(help = "Issue number or identifier")]
        id: String,
    },
    #[command(about = "Add labels to an issue")]
    Label {
        #[arg(help = "Issue number or identifier")]
        id: String,
        #[arg(help = "Labels to add")]
        labels: Vec<String>,
    },
    #[command(about = "Assign an issue to a user")]
    Assign {
        #[arg(help = "Issue number or identifier")]
        id: String,
        #[arg(help = "Assignee login")]
        assignee: String,
    },
    #[command(about = "Triage open issues: labels, duplicates, assignee, and a plan")]
    Triage {
        #[arg(help = "Issue numbers or identifiers to triage (default: all open)")]
        ids: Vec<String>,
        #[arg(long, help = "Apply labels, assignee, and the plan comment")]
        apply: bool,
        #[arg(long, help = "Do not comment the plan when applying")]
        no_comment: bool,
        #[arg(long, help = "Maximum issues to triage")]
        limit: Option<usize>,
    },
}

#[derive(Args, Debug)]
pub struct ShipArgs {
    #[arg(help = "Issue number or identifier (omit with --pick)")]
    pub issue: Option<String>,
    #[arg(long, help = "Pick the next open issue instead of naming one")]
    pub pick: bool,
    #[arg(long, help = "Restrict --pick to issues with this label")]
    pub label: Option<String>,
    #[arg(short, long, help = "Plan the work only and stop")]
    pub plan_only: bool,
    #[arg(long, help = "Skip the planning stage")]
    pub no_plan: bool,
    #[arg(long, help = "Test command to run before opening the pull request")]
    pub test_command: Option<String>,
    #[arg(long, help = "Open the pull request as a draft")]
    pub draft: bool,
    #[arg(long, help = "Implement and test without opening a pull request")]
    pub no_pr: bool,
    #[arg(long, help = "Provider to run the agent with")]
    pub provider: Option<String>,
    #[arg(long, help = "Model to run the agent with")]
    pub model: Option<String>,
    #[arg(long, help = "Turns allowed per agent stage")]
    pub max_turns: Option<usize>,
    #[arg(long, help = "Emit the ship report as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct CommitArgs {
    #[arg(short, long, help = "Commit message (generated when omitted)")]
    pub message: Option<String>,
    #[arg(long, help = "Stage all changes before committing")]
    pub all: bool,
    #[arg(long, help = "Scan for secrets without committing")]
    pub scan_only: bool,
    #[arg(long, help = "Commit even when the secret scan finds matches")]
    pub allow_secrets: bool,
    #[arg(long, help = "Sign the commit")]
    pub sign: bool,
    #[arg(long, help = "Emit the result as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct SigningArgs {
    #[command(subcommand)]
    pub action: Option<SigningAction>,
}

#[derive(Subcommand, Debug)]
pub enum SigningAction {
    #[command(about = "Show the commit signing configuration")]
    Status {
        #[arg(long, help = "Emit the status as JSON")]
        json: bool,
    },
    #[command(about = "Configure commit signing (ssh key or gpg key id)")]
    Setup {
        #[arg(long, default_value = "ssh", help = "Signing format: ssh or gpg")]
        format: String,
        #[arg(long, help = "SSH key path or GPG key id")]
        key: Option<String>,
        #[arg(long, help = "Email for the allowed signers entry")]
        email: Option<String>,
        #[arg(long, help = "Emit the status as JSON")]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct ProtectArgs {
    #[arg(help = "Branch to inspect (default: current branch)")]
    pub branch: Option<String>,
    #[arg(long, help = "Repository in owner/repo form")]
    pub repo: Option<String>,
    #[arg(long, help = "Emit the status as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct SemverArgs {
    #[arg(long, help = "Base git ref (defaults to the latest tag)")]
    pub base: Option<String>,
    #[arg(long, help = "Head git ref (defaults to HEAD)")]
    pub head: Option<String>,
    #[arg(long, help = "Emit the report as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ChangelogArgs {
    #[arg(long, help = "Start of the commit range (defaults to the latest tag)")]
    pub from: Option<String>,
    #[arg(long, help = "End of the commit range (defaults to HEAD)")]
    pub to: Option<String>,
    #[arg(long, help = "Version heading (defaults to Unreleased)")]
    pub version: Option<String>,
    #[arg(long, help = "Release date shown in the heading")]
    pub date: Option<String>,
    #[arg(long, help = "Include merge commits")]
    pub include_merges: bool,
    #[arg(long, help = "Base repository URL for pull request links")]
    pub repo_url: Option<String>,
    #[arg(long, help = "Prepend the section to the configured changelog file")]
    pub write: bool,
    #[arg(long, help = "Prepend the section to this file instead of printing it")]
    pub output: Option<PathBuf>,
    #[arg(long, help = "Emit the section as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ReleaseArgs {
    #[arg(long, help = "Version bump: patch, minor, or major (default patch)")]
    pub bump: Option<String>,
    #[arg(long, help = "Use an explicit version instead of bumping")]
    pub version: Option<String>,
    #[arg(long, help = "Release date shown in the heading (defaults to today)")]
    pub date: Option<String>,
    #[arg(
        long,
        help = "Start of the changelog range (defaults to the latest tag)"
    )]
    pub from: Option<String>,
    #[arg(long, help = "Base repository URL for pull request and compare links")]
    pub repo_url: Option<String>,
    #[arg(long, help = "Write the release notes to this file")]
    pub notes_file: Option<PathBuf>,
    #[arg(
        long,
        help = "Write the version, changelog, and tag instead of printing the plan"
    )]
    pub apply: bool,
    #[arg(long, help = "Skip the git commit when applying")]
    pub no_commit: bool,
    #[arg(long, help = "Skip creating the git tag when applying")]
    pub no_tag: bool,
    #[arg(long, help = "Leave the changelog file untouched when applying")]
    pub no_changelog: bool,
    #[arg(
        long,
        help = "Apply even when the working tree has uncommitted changes"
    )]
    pub allow_dirty: bool,
    #[arg(long, help = "Emit the plan or outcome as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct CiArgs {
    #[command(subcommand)]
    pub action: CiAction,
}

#[derive(Subcommand, Debug)]
pub enum CiAction {
    #[command(about = "Watch a pull request's CI checks and attempt fixes on failure")]
    Watch(CiWatchArgs),
}

#[derive(Args, Debug, Default)]
pub struct CiWatchArgs {
    #[arg(help = "Pull request number")]
    pub number: u64,
    #[arg(long, help = "Check the current status once and exit")]
    pub once: bool,
    #[arg(long, help = "Report failures without attempting automatic fixes")]
    pub no_fix: bool,
    #[arg(long, help = "Override the poll interval in seconds")]
    pub interval: Option<u64>,
    #[arg(long, help = "Override the maximum fix attempts")]
    pub max_attempts: Option<usize>,
    #[arg(long, help = "Repository in owner/repo form")]
    pub repo: Option<String>,
    #[arg(long, help = "Emit the final report as JSON")]
    pub json: bool,
}

#[derive(Args, Debug, Default)]
pub struct PrCreateArgs {
    #[arg(long, help = "Pull request title")]
    pub title: Option<String>,
    #[arg(long, help = "Pull request body in markdown")]
    pub body: Option<String>,
    #[arg(long, help = "Branch to create or use")]
    pub branch: Option<String>,
    #[arg(long, help = "Base branch (defaults to origin/HEAD, then main/master)")]
    pub base: Option<String>,
    #[arg(long, help = "Open the pull request as a draft")]
    pub draft: bool,
    #[arg(long = "label", help = "Label to add (repeatable)")]
    pub labels: Vec<String>,
    #[arg(long, help = "Issue number to close")]
    pub issue: Option<String>,
    #[arg(long, help = "Commit message override")]
    pub message: Option<String>,
    #[arg(
        long = "verify",
        help = "Verification step for the PR body (repeatable)"
    )]
    pub verification: Vec<String>,
    #[arg(long, help = "Emit the result as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ModelsArgs {
    #[arg(help = "Only list models for this provider, or `roles`/`routes` for the routing tables")]
    pub provider: Option<String>,
    #[arg(long, help = "Show the configured model role table")]
    pub roles: bool,
    #[arg(
        long,
        help = "Show resolved model routes with the reason each was chosen"
    )]
    pub routes: bool,
}

#[derive(Args, Debug)]
pub struct AuthArgs {
    #[command(subcommand)]
    pub action: Option<AuthAction>,
}

#[derive(Subcommand, Debug)]
pub enum AuthAction {
    #[command(about = "Store an API key for a provider")]
    Set {
        #[arg(help = "Provider name")]
        provider: String,
        #[arg(help = "API key (prompted when omitted)")]
        key: Option<String>,
    },
    #[command(about = "Remove a stored API key for a provider")]
    Remove {
        #[arg(help = "Provider name")]
        provider: String,
    },
    #[command(about = "Move plaintext API keys from config.toml into the secret store")]
    Migrate,
    #[command(about = "Show which providers resolve from env, keychain, file, or config")]
    Status,
}

#[derive(Subcommand, Debug)]
pub enum HooksAction {
    #[command(about = "List the loaded hooks")]
    List,
    #[command(about = "Run matching hooks against a sample payload")]
    Test {
        #[arg(
            help = "Hook event: session_start, user_prompt_submit, pre_tool_use, post_tool_use, permission_decision, agent_stop"
        )]
        event: String,
        #[arg(long, help = "Tool name used for matchers and payload")]
        tool: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum SessionsAction {
    #[command(about = "List saved sessions, optionally only live ones")]
    List {
        #[arg(long, help = "Only show sessions currently hosted by a running server")]
        live: bool,
        #[arg(long = "tag", help = "Only show sessions with this tag (repeatable)")]
        tags: Vec<String>,
        #[arg(long, help = "Only show sessions in this folder")]
        folder: Option<String>,
        #[arg(long, help = "Only show sessions that have no folder")]
        unfiled: bool,
        #[arg(
            long,
            help = "Only show sessions whose id, title, label, model, cwd, folder, or tags contain this text"
        )]
        search: Option<String>,
        #[arg(long, help = "Only show pinned sessions")]
        pinned: bool,
    },
    #[command(about = "List the folders sessions are filed under, with session counts")]
    Folders {
        #[arg(long, help = "Emit the folder counts as JSON")]
        json: bool,
    },
    #[command(about = "Export a session as JSON, markdown, HTML, cast, PDF, OpenAI, or Anthropic")]
    Export {
        #[arg(help = "Session id")]
        id: String,
        #[arg(
            long,
            default_value = "md",
            help = "Output format: json, md, html, cast (asciinema v2), pdf, openai, or anthropic"
        )]
        format: String,
        #[arg(short, long, help = "Write to a file instead of stdout")]
        output: Option<PathBuf>,
    },
    #[command(about = "Rewrite a session file losslessly, dropping superseded records")]
    Compact {
        #[arg(help = "Session id")]
        id: String,
        #[arg(long, help = "Rewrite the session file in place (dry run otherwise)")]
        write: bool,
        #[arg(long, help = "Print the compaction result as JSON")]
        json: bool,
    },
    #[command(about = "Import a session from JSON, OpenAI, or Anthropic messages")]
    Import {
        #[arg(help = "Path to an exported JSON or message file")]
        file: PathBuf,
        #[arg(
            long,
            default_value = "auto",
            help = "Input format: auto, json, openai, or anthropic"
        )]
        format: String,
    },
    #[command(about = "Resume an interrupted long session")]
    Long {
        #[arg(help = "Long session id")]
        id: String,
    },
    #[command(about = "Search indexed sessions by text")]
    Search {
        #[arg(help = "Query text (terms are AND-ed; wrap words in quotes for a phrase)")]
        query: Vec<String>,
        #[arg(long, help = "Only search sessions from this working directory")]
        cwd: Option<String>,
        #[arg(long, help = "Only search sessions using this model")]
        model: Option<String>,
        #[arg(long, help = "Only search sessions updated within the last N days")]
        since: Option<u64>,
        #[arg(
            long,
            default_value = "20",
            help = "Maximum number of sessions to return"
        )]
        limit: usize,
        #[arg(long, help = "Emit ranked results as JSON")]
        json: bool,
    },
    #[command(about = "Fork a session into an independent branch")]
    Fork {
        #[arg(help = "Session id to fork")]
        id: String,
        #[arg(
            long,
            value_name = "N",
            help = "Fork after this user turn (defaults to the current end)"
        )]
        at_turn: Option<usize>,
        #[arg(
            long,
            value_name = "N",
            conflicts_with = "at_turn",
            help = "Fork after this message index, counted from 1"
        )]
        at_message: Option<usize>,
        #[arg(
            long = "name",
            alias = "label",
            value_name = "LABEL",
            help = "Label for the fork"
        )]
        name: Option<String>,
    },
    #[command(about = "List forks of a session")]
    Forks {
        #[arg(help = "Parent session id")]
        id: String,
        #[arg(long, help = "Emit forks as JSON")]
        json: bool,
    },
    #[command(about = "Compare two sessions' turns, files, and usage side by side")]
    Compare {
        #[arg(help = "First session id")]
        a: String,
        #[arg(help = "Second session id")]
        b: String,
        #[arg(long, help = "Emit the comparison as JSON")]
        json: bool,
    },
    #[command(about = "Rebuild the session search index")]
    Reindex,
    #[command(
        name = "rm",
        alias = "delete",
        alias = "remove",
        about = "Delete a saved session along with its index entry"
    )]
    Rm {
        #[arg(help = "Session id")]
        id: String,
    },
    #[command(about = "Delete sessions older than a number of days")]
    Prune {
        #[arg(long, help = "Remove sessions not updated in this many days")]
        older_than: u64,
    },
    #[command(about = "Compare the transcripts of two sessions")]
    Diff {
        #[arg(help = "Session id of the baseline run")]
        left: String,
        #[arg(help = "Session id of the candidate run")]
        right: String,
        #[arg(long, help = "Emit the diff as JSON")]
        json: bool,
        #[arg(long, help = "Only show entries that differ between the runs")]
        only_changes: bool,
        #[arg(long, help = "Include reasoning blocks when comparing")]
        include_thinking: bool,
        #[arg(long, help = "Ignore whitespace differences in text")]
        ignore_whitespace: bool,
        #[arg(
            long,
            default_value = "500",
            help = "Truncate each displayed side to this many characters (0 for no limit)"
        )]
        max_chars: usize,
        #[arg(short, long, help = "Write the diff to a file instead of stdout")]
        output: Option<PathBuf>,
    },
    #[command(about = "Add tags to a session")]
    Tag {
        #[arg(help = "Session id")]
        id: String,
        #[arg(help = "Tags to add")]
        tags: Vec<String>,
    },
    #[command(about = "Remove tags from a session")]
    Untag {
        #[arg(help = "Session id")]
        id: String,
        #[arg(help = "Tags to remove")]
        tags: Vec<String>,
    },
    #[command(about = "Pin a session to the top of the list")]
    Pin {
        #[arg(help = "Session id")]
        id: String,
    },
    #[command(about = "Unpin a session")]
    Unpin {
        #[arg(help = "Session id")]
        id: String,
    },
    #[command(about = "Set or clear a session folder")]
    Folder {
        #[arg(help = "Session id")]
        id: String,
        #[arg(help = "Folder name (omit to clear)")]
        name: Option<String>,
    },
    #[command(about = "List transcript bookmarks for a session")]
    Bookmarks {
        #[arg(help = "Session id")]
        id: String,
    },
    #[command(about = "Bookmark a message in a session transcript")]
    Bookmark {
        #[arg(help = "Session id")]
        id: String,
        #[arg(help = "Message index")]
        message_index: usize,
        #[arg(help = "Optional label")]
        label: Option<String>,
    },
    #[command(about = "Remove a transcript bookmark")]
    Unbookmark {
        #[arg(help = "Session id")]
        id: String,
        #[arg(help = "Message index")]
        message_index: usize,
    },
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct SessionsArgs {
    #[command(subcommand)]
    pub action: Option<SessionsAction>,
    #[arg(long, help = "Search sessions for text")]
    pub search: Option<String>,
    #[arg(long, help = "Only search sessions from this working directory")]
    pub cwd: Option<String>,
    #[arg(long, help = "Only search sessions using this model")]
    pub model: Option<String>,
    #[arg(long, help = "Only search sessions updated within the last N days")]
    pub since: Option<u64>,
    #[arg(long, help = "Only show sessions currently hosted by a running server")]
    pub live: bool,
    #[arg(long = "tag", help = "Only show sessions with this tag (repeatable)")]
    pub tags: Vec<String>,
    #[arg(long, help = "Only show sessions in this folder")]
    pub folder: Option<String>,
    #[arg(long, help = "Only show sessions that have no folder")]
    pub unfiled: bool,
    #[arg(long, help = "Only show pinned sessions")]
    pub pinned: bool,
}

#[derive(Subcommand, Debug)]
pub enum SkillsAction {
    #[command(about = "List loaded skills")]
    List,
    #[command(about = "Print a skill's resolved instructions")]
    Show {
        #[arg(help = "Skill name")]
        name: String,
    },
    #[command(about = "Install skills from a git repository")]
    Add {
        #[arg(help = "Git repository URL")]
        url: String,
        #[arg(
            long = "ref",
            value_name = "REF",
            help = "Branch, tag, or ref to install"
        )]
        git_ref: Option<String>,
        #[arg(long, help = "Replace an existing skill with the same name")]
        force: bool,
    },
    #[command(about = "Remove a skill from the config skills directory")]
    Remove {
        #[arg(help = "Skill name")]
        name: String,
    },
    #[command(about = "Update installed skills to the latest commits")]
    Update {
        #[arg(help = "Skill name (all installed skills when omitted)")]
        name: Option<String>,
    },
}

#[derive(Args, Debug)]
pub struct SkillsArgs {
    #[command(subcommand)]
    pub action: Option<SkillsAction>,
}

#[derive(Args, Debug)]
pub struct ConflictsArgs {
    #[command(subcommand)]
    pub action: Option<ConflictsAction>,
}

#[derive(Subcommand, Debug)]
pub enum ConflictsAction {
    #[command(about = "List files with unresolved merge conflicts")]
    List {
        #[arg(long, help = "Print the conflict list as JSON")]
        json: bool,
    },
    #[command(about = "Show both sides of every conflict with context and recent commits")]
    Show {
        #[arg(help = "Conflicted file to show (defaults to all of them)")]
        file: Option<String>,
        #[arg(long, help = "Print the conflicts as JSON")]
        json: bool,
    },
    #[command(about = "Resolve a conflicted file and print every choice made")]
    Resolve {
        #[arg(help = "Conflicted file to resolve")]
        file: String,
        #[arg(
            long,
            value_name = "SIDE",
            help = "Resolution to apply: ours, theirs, or union"
        )]
        choose: String,
        #[arg(long, help = "Print the resolved content without writing the file")]
        dry_run: bool,
        #[arg(long, help = "Compile the affected crate after writing")]
        verify: bool,
    },
}

#[derive(Args, Debug)]
pub struct ReplayArgs {
    #[arg(help = "Session fixture recorded from a previous run")]
    pub fixture: PathBuf,
    #[arg(
        long,
        help = "Prompt to replay instead of the one stored in the fixture"
    )]
    pub prompt: Option<String>,
    #[arg(long, help = "Print the replay result as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct BenchArgs {
    #[command(subcommand)]
    pub action: Option<BenchAction>,
}

#[derive(Args, Debug)]
pub struct PerfArgs {
    #[command(subcommand)]
    pub action: Option<PerfAction>,
}

#[derive(Subcommand, Debug)]
pub enum PerfAction {
    #[command(about = "Time hot-path workloads and compare against a stored baseline")]
    Run {
        #[arg(long, default_value_t = tipple_tools::DEFAULT_ITERATIONS, help = "Iterations per workload")]
        iterations: u32,
        #[arg(long, help = "Run only workloads whose name contains this text")]
        filter: Option<String>,
        #[arg(
            long,
            default_value = "main",
            help = "Baseline label to compare against"
        )]
        baseline: String,
        #[arg(
            long,
            value_name = "LABEL",
            help = "Save this run as a baseline under this label"
        )]
        save_baseline: Option<String>,
        #[arg(
            long,
            default_value_t = tipple_tools::DEFAULT_THRESHOLD_PCT,
            help = "Fail when a workload regresses by more than this percent"
        )]
        threshold: f64,
        #[arg(long, help = "Print the run and comparison as JSON")]
        json: bool,
    },
    #[command(about = "Name the hottest functions of a run via perf or a timing wrapper")]
    Sample {
        #[arg(long, default_value_t = tipple_tools::DEFAULT_ITERATIONS, help = "Iterations per workload for the timing wrapper")]
        iterations: u32,
        #[arg(long, default_value_t = 8, help = "Maximum functions to report")]
        top: usize,
        #[arg(long, help = "Print the profile as JSON")]
        json: bool,
        #[arg(
            last = true,
            help = "Command to profile; omit for the built-in workloads"
        )]
        command: Vec<String>,
    },
    #[command(about = "List stored performance baselines")]
    List {
        #[arg(long, help = "Print the baseline list as JSON")]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum BenchAction {
    #[command(about = "Score candidate model routes on an eval suite")]
    Run {
        #[arg(default_value = "core", help = "Eval suite name or path")]
        suite: String,
        #[arg(
            long,
            value_name = "ROUTES",
            help = "Comma-separated provider/model routes to score"
        )]
        models: String,
        #[arg(long, help = "Role the winning route is meant for")]
        role: Option<String>,
        #[arg(long, help = "Run only cases whose name contains this text")]
        filter: Option<String>,
        #[arg(long, help = "Print the run as JSON")]
        json: bool,
        #[arg(long, help = "Do not save the run under the state directory")]
        no_save: bool,
        #[arg(long, help = "Write the winning route into [roles] for --role")]
        apply: bool,
    },
    #[command(about = "Show a saved benchmark run")]
    Report {
        #[arg(help = "Run id (defaults to the newest)")]
        id: Option<String>,
        #[arg(long, help = "Print the run as JSON")]
        json: bool,
    },
    #[command(about = "Pick the best route per role from a benchmark run")]
    Pick {
        #[arg(
            long,
            help = "Role to route (defaults to the role recorded on the run)"
        )]
        role: Option<String>,
        #[arg(long, help = "Run id (defaults to the newest)")]
        run: Option<String>,
        #[arg(long, help = "Write the winning route into [roles]")]
        apply: bool,
        #[arg(long, help = "Print the pick as JSON")]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct EvalArgs {
    #[command(subcommand)]
    pub action: Option<EvalAction>,
}

#[derive(Subcommand, Debug)]
pub enum EvalAction {
    #[command(about = "List built-in and project eval suites")]
    Suites,
    #[command(about = "Run an eval suite and grade its cases")]
    Run {
        #[arg(help = "Suite name or path to a suite TOML file")]
        suite: String,
        #[arg(long, help = "Model to evaluate")]
        model: Option<String>,
        #[arg(long, help = "Provider to evaluate")]
        provider: Option<String>,
        #[arg(long, help = "Only run cases whose name contains this text")]
        filter: Option<String>,
        #[arg(long, help = "Emit results as JSON")]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct PluginsArgs {
    #[command(subcommand)]
    pub action: Option<PluginsAction>,
}

#[derive(Args, Debug)]
pub struct MockArgs {
    #[command(subcommand)]
    pub action: Option<MockAction>,
}

#[derive(Subcommand, Debug)]
pub enum MockAction {
    #[command(about = "Validate a mock route table")]
    Check {
        #[arg(help = "Route table file (defaults to .tippletree/mock-routes.toml)")]
        routes: Option<String>,
        #[arg(long, help = "Print the routes as JSON")]
        json: bool,
    },
    #[command(about = "Serve the routes over HTTP until interrupted")]
    Serve {
        #[arg(help = "Route table file (defaults to .tippletree/mock-routes.toml)")]
        routes: Option<String>,
        #[arg(long, default_value = "127.0.0.1", help = "Address to bind")]
        host: String,
        #[arg(
            long,
            default_value_t = 8080,
            help = "Port to bind (0 picks a free port)"
        )]
        port: u16,
        #[arg(long, help = "Do not log requests")]
        quiet: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum PluginsAction {
    #[command(about = "List installed plugins")]
    List,
    #[command(about = "Install a plugin from a git repository")]
    Add {
        #[arg(help = "Git repository URL")]
        url: String,
        #[arg(
            long = "ref",
            value_name = "REF",
            help = "Branch, tag, or ref to install"
        )]
        git_ref: Option<String>,
        #[arg(long, help = "Replace an existing plugin with the same name")]
        force: bool,
    },
    #[command(about = "Remove an installed plugin")]
    Remove {
        #[arg(help = "Plugin name")]
        name: String,
    },
    #[command(about = "Enable an installed plugin")]
    Enable {
        #[arg(help = "Plugin name")]
        name: String,
    },
    #[command(about = "Disable an installed plugin without removing it")]
    Disable {
        #[arg(help = "Plugin name")]
        name: String,
    },
    #[command(about = "Search the plugin marketplace index")]
    Search {
        #[arg(help = "Search text matched against names, descriptions, authors, and tags")]
        query: Option<String>,
        #[arg(
            long,
            help = "Marketplace index path or URL (overrides [marketplace] index)"
        )]
        index: Option<String>,
        #[arg(long, help = "Print the matching entries as JSON")]
        json: bool,
    },
    #[command(about = "Verify marketplace index signatures")]
    Verify {
        #[arg(
            long,
            help = "Marketplace index path or URL (overrides [marketplace] index)"
        )]
        index: Option<String>,
        #[arg(
            long,
            help = "Ed25519 public key in hex (overrides [marketplace] public_key)"
        )]
        public_key: Option<String>,
        #[arg(long, help = "Print the verification result as JSON")]
        json: bool,
    },
    #[command(about = "Update installed plugins from the marketplace index")]
    Update {
        #[arg(help = "Installed plugin to update (all installed plugins when omitted)")]
        name: Option<String>,
        #[arg(
            long,
            help = "Marketplace index path or URL (overrides [marketplace] index)"
        )]
        index: Option<String>,
        #[arg(long, help = "Print the results as JSON")]
        json: bool,
    },
    #[command(about = "Validate a plugin directory before publishing it")]
    Validate {
        #[arg(help = "Plugin directory holding .tipple-plugin.toml")]
        dir: String,
        #[arg(long, help = "Print the result as JSON")]
        json: bool,
    },
    #[command(about = "Pack a plugin directory into a .tar.gz archive with its sha256")]
    Pack {
        #[arg(help = "Plugin directory holding .tipple-plugin.toml")]
        dir: String,
        #[arg(
            long,
            value_name = "FILE",
            help = "Archive path (defaults to <name>-<version>.tar.gz)"
        )]
        output: Option<String>,
        #[arg(long, help = "Print the archive path and sha256 as JSON")]
        json: bool,
    },
    #[command(about = "Install a plugin from the marketplace index")]
    Install {
        #[arg(help = "Marketplace entry name")]
        name: String,
        #[arg(
            long,
            help = "Marketplace index path or URL (overrides [marketplace] index)"
        )]
        index: Option<String>,
        #[arg(long, help = "Replace an existing plugin with the same name")]
        force: bool,
        #[arg(long, help = "Print the installed plugin as JSON")]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct KeysArgs {
    #[command(subcommand)]
    pub action: Option<KeysAction>,
}

#[derive(Subcommand, Debug)]
pub enum KeysAction {
    #[command(about = "List every keybinding action with its chord")]
    List,
    #[command(about = "Set a keybinding action chord in config")]
    Set {
        #[arg(help = "Action name")]
        action: String,
        #[arg(help = "Key chord, e.g. ctrl+p or ctrl+shift+f")]
        chord: String,
    },
    #[command(about = "List or apply a keybinding preset (vim, emacs, chrome, default)")]
    Preset {
        #[arg(help = "Preset name, or `list` (default)")]
        name: Option<String>,
    },
}

#[derive(Args, Debug)]
pub struct ServeArgs {
    #[arg(long, help = "Default model for new sessions")]
    pub model: Option<String>,
    #[arg(long, help = "Default provider for new sessions")]
    pub provider: Option<String>,
    #[arg(
        long,
        help = "Serve the embedded browser UI over HTTP instead of stdio JSON-RPC"
    )]
    pub web: bool,
    #[arg(
        long,
        default_value = "127.0.0.1",
        help = "Bind address for --web (use 0.0.0.0 only on trusted networks)"
    )]
    pub host: String,
    #[arg(
        long,
        default_value_t = 8787,
        help = "Port for --web (0 picks a free port)"
    )]
    pub port: u16,
    #[arg(long, help = "Use a fixed web access token instead of generating one")]
    pub token: Option<String>,
}

#[derive(Args, Debug)]
pub struct AgentArgs {
    #[command(subcommand)]
    pub action: Option<AgentAction>,
}

#[derive(Args, Debug)]
pub struct SnippetsArgs {
    #[command(subcommand)]
    pub action: Option<SnippetAction>,
}

#[derive(Args, Debug)]
pub struct HttpArgs {
    #[command(subcommand)]
    pub action: Option<HttpAction>,
}

#[derive(Subcommand, Debug)]
pub enum HttpAction {
    #[command(about = "List saved HTTP requests from .tippletree/http-requests/")]
    List,
    #[command(about = "Show one saved HTTP request")]
    Show {
        #[arg(help = "Saved request name")]
        name: String,
    },
    #[command(about = "Send one saved HTTP request")]
    Run {
        #[arg(help = "Saved request name")]
        name: String,
        #[arg(
            long = "param",
            value_name = "NAME=VALUE",
            help = "Override a saved request parameter"
        )]
        params: Vec<String>,
        #[arg(
            long,
            help = "Allow loopback, private, and link-local targets such as a local mock server"
        )]
        allow_private: bool,
    },
    #[command(about = "Serve canned responses from a route table for offline runs")]
    Mock {
        #[arg(
            help = "TOML file of [[route]] entries with method, path, status, headers, and body"
        )]
        routes: std::path::PathBuf,
        #[arg(long, help = "Port to bind on 127.0.0.1 (default: an ephemeral port)")]
        port: Option<u16>,
    },
}

#[derive(Subcommand, Debug)]
pub enum SnippetAction {
    #[command(about = "List built-in and user-defined prompt snippets")]
    List,
    #[command(about = "Show one snippet's prompt and source")]
    Show {
        #[arg(help = "Snippet name")]
        name: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum AgentAction {
    #[command(about = "List built-in and user-defined agents")]
    List,
    #[command(about = "Show one agent's metadata and prompt")]
    Show {
        #[arg(help = "Agent name")]
        name: String,
    },
}

#[derive(Args, Debug)]
pub struct McpArgs {
    #[command(subcommand)]
    pub action: Option<McpAction>,
}

#[derive(Subcommand, Debug)]
pub enum McpAction {
    #[command(about = "List configured MCP servers")]
    List,
    #[command(about = "Add a stdio or streamable HTTP MCP server")]
    Add {
        #[arg(help = "Server name")]
        name: String,
        #[arg(long, help = "Server URL for streamable HTTP instead of a command")]
        url: Option<String>,
        #[arg(
            long = "header",
            value_name = "KEY=VALUE",
            help = "HTTP header (repeatable)"
        )]
        headers: Vec<String>,
        #[arg(
            long = "env",
            value_name = "KEY=VALUE",
            help = "Environment variable (repeatable)"
        )]
        env: Vec<String>,
        #[arg(
            last = true,
            value_name = "COMMAND",
            help = "Server command followed by its arguments"
        )]
        command: Vec<String>,
    },
    #[command(about = "Remove a configured MCP server")]
    Remove {
        #[arg(help = "Server name")]
        name: String,
    },
    #[command(about = "Connect to an MCP server and list its tools")]
    Test {
        #[arg(help = "Server name")]
        name: String,
    },
    #[command(about = "Browse well-known MCP servers")]
    Catalog {
        #[arg(help = "Search text matched against names, descriptions, and tags")]
        query: Option<String>,
        #[arg(long, help = "Print the catalog as JSON")]
        json: bool,
    },
    #[command(about = "Add a well-known MCP server from the catalog")]
    Install {
        #[arg(help = "Catalog entry name (see `tipple mcp catalog`)")]
        name: String,
        #[arg(long, help = "Store the server under a different name")]
        alias: Option<String>,
        #[arg(
            long = "env",
            value_name = "KEY=VALUE",
            help = "Value for a variable the server needs (repeatable)"
        )]
        env: Vec<String>,
    },
}

#[derive(Args, Debug)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: Option<ConfigAction>,
}

#[derive(Subcommand, Debug)]
pub enum ConfigAction {
    #[command(about = "List effective config keys with secret values masked")]
    List {
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,
    },
    #[command(about = "Print one effective config value")]
    Get {
        #[arg(help = "Config key, e.g. providers.openai.api_key")]
        key: String,
    },
    #[command(about = "Print the effective config as redacted TOML")]
    Show,
    #[command(
        about = "Show effective config values against defaults with the layer that set each one"
    )]
    Diff {
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,
    },
    #[command(about = "Validate config values and print issues with key paths")]
    Validate {
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,
    },
    #[command(about = "Upgrade config to the current schema version")]
    Migrate,
    #[command(about = "Set a scalar config key with validation")]
    Set {
        #[arg(help = "Config key, e.g. general.model or budget.daily_usd")]
        key: String,
        #[arg(help = "New value")]
        value: String,
    },
    #[command(about = "Remove one config key from config.toml")]
    Unset {
        #[arg(help = "Config key to remove, e.g. general.model")]
        key: String,
        #[arg(long, help = "Print the result as JSON")]
        json: bool,
    },
    #[command(about = "Manage named config profiles")]
    Profile(ProfileArgs),
}

#[derive(Args, Debug)]
pub struct ProfileArgs {
    #[command(subcommand)]
    pub action: Option<ProfileAction>,
}

#[derive(Subcommand, Debug)]
pub enum ProfileAction {
    #[command(about = "List saved config profiles")]
    List,
    #[command(about = "Print a profile's config overlay")]
    Show {
        #[arg(help = "Profile name")]
        name: String,
    },
    #[command(about = "Create a profile from the current effective config")]
    Create {
        #[arg(help = "Profile name")]
        name: String,
        #[arg(long, help = "Overwrite an existing profile")]
        force: bool,
    },
    #[command(about = "Switch this project to a profile")]
    Use {
        #[arg(help = "Profile name")]
        name: String,
        #[arg(
            long,
            help = "Set the global default profile instead of the project one"
        )]
        global: bool,
    },
    #[command(about = "Clear the project or global profile selection")]
    Off {
        #[arg(
            long,
            help = "Clear the global default profile instead of the project one"
        )]
        global: bool,
    },
    #[command(about = "Delete a saved profile")]
    Delete {
        #[arg(help = "Profile name")]
        name: String,
    },
    #[command(about = "Set a scalar config key inside a profile")]
    Set {
        #[arg(help = "Profile name")]
        name: String,
        #[arg(help = "Config key, e.g. general.model")]
        key: String,
        #[arg(help = "New value")]
        value: String,
    },
}

#[derive(Args, Debug)]
pub struct ThemesArgs {
    #[command(subcommand)]
    pub action: Option<ThemesAction>,
}

#[derive(Subcommand, Debug)]
pub enum ThemesAction {
    #[command(about = "List built-in and custom themes and mark the active one")]
    List {
        #[arg(long, help = "Print themes as JSON")]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct UndoArgs {
    #[arg(long, help = "Revert every checkpoint for the session")]
    pub all: bool,
    #[arg(long, help = "List checkpoints without reverting anything")]
    pub list: bool,
    #[arg(long, help = "Session id (defaults to the most recent session)")]
    pub session: Option<String>,
}

#[derive(Args, Debug)]
pub struct UndoTreeArgs {
    #[command(subcommand)]
    pub action: Option<UndoTreeAction>,
    #[arg(long, help = "Session id (defaults to the most recent session)")]
    pub session: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum UndoTreeAction {
    #[command(about = "List workspace turns captured for this session")]
    List {
        #[arg(long, help = "Emit JSON instead of text")]
        json: bool,
    },
    #[command(about = "Capture the workspace as a new turn")]
    Capture {
        #[arg(default_value = "manual checkpoint", help = "Label for the turn")]
        label: String,
        #[arg(long, help = "Workspace directory (defaults to cwd)")]
        cwd: Option<String>,
    },
    #[command(about = "Show the files a turn changed, or a line diff for one file")]
    Diff {
        #[arg(long, help = "Turn to inspect")]
        turn: u64,
        #[arg(long, help = "Limit the diff to a single file path")]
        path: Option<String>,
        #[arg(long, help = "Emit JSON instead of text")]
        json: bool,
    },
    #[command(about = "Restore one file or the whole tree to an earlier turn")]
    Restore {
        #[arg(long, help = "Turn to restore")]
        turn: u64,
        #[arg(long, help = "Restore only this file path")]
        path: Option<String>,
        #[arg(long, help = "Overwrite files that changed since the last checkpoint")]
        force: bool,
        #[arg(long, help = "Workspace directory (defaults to cwd)")]
        cwd: Option<String>,
        #[arg(long, help = "Emit JSON instead of text")]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct PolicyCheckArgs {
    #[command(subcommand)]
    pub action: PolicyCheckAction,
}

#[derive(Subcommand, Debug)]
pub enum PolicyCheckAction {
    #[command(about = "Evaluate the configured policy rules for one action and target")]
    Check {
        #[arg(help = "Action to evaluate: read, write, exec, or net")]
        action: String,
        #[arg(help = "Path for read/write, the command string for exec, or the host for net")]
        target: String,
        #[arg(
            long,
            help = "Workspace directory for path normalization (defaults to cwd)"
        )]
        cwd: Option<String>,
        #[arg(long, help = "Emit JSON instead of text")]
        json: bool,
    },
    #[command(
        about = "Explain which policy rule or allowlist entry matches a shell command, or that it would ask"
    )]
    Explain {
        #[arg(help = "Shell command line to explain")]
        command: String,
        #[arg(
            long,
            help = "Workspace directory for path normalization (defaults to cwd)"
        )]
        cwd: Option<String>,
        #[arg(long, help = "Emit JSON instead of text")]
        json: bool,
    },
    #[command(
        about = "Simulate a shell command and show whether it is allowed and by which rule or allowlist entry"
    )]
    Simulate {
        #[arg(help = "Shell command line to simulate")]
        command: String,
        #[arg(
            long,
            help = "Workspace directory for path normalization (defaults to cwd)"
        )]
        cwd: Option<String>,
        #[arg(long, help = "Emit JSON instead of text")]
        json: bool,
    },
    #[command(about = "Show the org, project, and user policy layers and the merged rule set")]
    Layers {
        #[arg(
            long,
            help = "Workspace directory used to find .tippletree/policy.toml (defaults to cwd)"
        )]
        cwd: Option<String>,
        #[arg(long, help = "Emit JSON instead of text")]
        json: bool,
    },
    #[command(about = "Set the active policy preset and show what changes")]
    SetPreset {
        #[arg(help = "Preset to apply: strict, balanced, or yolo")]
        preset: String,
        #[arg(
            long,
            help = "Workspace directory used to find .tippletree/policy.toml (defaults to cwd)"
        )]
        cwd: Option<String>,
        #[arg(long, help = "Emit JSON instead of text")]
        json: bool,
    },
    #[command(about = "Dry-run what the org and project policy layers would change")]
    Diff {
        #[arg(
            long,
            help = "Workspace directory used to find .tippletree/policy.toml (defaults to cwd)"
        )]
        cwd: Option<String>,
        #[arg(long, help = "Emit JSON instead of text")]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct BisectArgs {
    #[arg(
        long,
        value_name = "CMD",
        help = "Shell command that exits non-zero on the failing commit"
    )]
    pub test: String,
    #[arg(long, help = "Known good revision (auto-searched when omitted)")]
    pub good: Option<String>,
    #[arg(long, help = "Known bad revision (defaults to HEAD)")]
    pub bad: Option<String>,
    #[arg(long, help = "Maximum commits tested (default 20)")]
    pub max_steps: Option<usize>,
    #[arg(
        long,
        help = "Per-commit test timeout in milliseconds (default 120000)"
    )]
    pub timeout_ms: Option<u64>,
    #[arg(long, help = "Print the bisect result as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct RewindArgs {
    #[arg(long, help = "Session id (defaults to the most recent session)")]
    pub session: Option<String>,
    #[arg(long, help = "List turns without rewinding anything")]
    pub list: bool,
    #[arg(
        long,
        help = "Turn to rewind to: keeps this turn and drops later ones (0 drops every turn)"
    )]
    pub turn: Option<usize>,
    #[arg(
        long,
        help = "Leave workspace files untouched and only rewind the conversation"
    )]
    pub no_files: bool,
}

#[derive(Args, Debug)]
pub struct RevertArgs {
    #[arg(long, help = "Session id (defaults to the most recent session)")]
    pub session: Option<String>,
    #[arg(long, help = "List messages without reverting anything")]
    pub list: bool,
    #[arg(
        long,
        help = "Message to revert to: keeps this message and drops later ones (0 drops every message)"
    )]
    pub message: Option<usize>,
    #[arg(
        long,
        help = "Leave workspace files untouched and only revert the conversation"
    )]
    pub no_files: bool,
}

#[derive(Args, Debug)]
pub struct SnapshotArgs {
    #[command(subcommand)]
    pub action: Option<SnapshotAction>,
}

#[derive(Subcommand, Debug)]
pub enum SnapshotAction {
    #[command(about = "List workspace snapshots")]
    List,
    #[command(about = "Snapshot a workspace directory")]
    Create {
        #[arg(default_value = "manual snapshot", help = "Label for the snapshot")]
        label: String,
        #[arg(long, help = "Workspace directory to snapshot (defaults to cwd)")]
        cwd: Option<String>,
    },
    #[command(about = "Restore a workspace directory to a snapshot")]
    Restore {
        #[arg(help = "Snapshot id")]
        id: String,
        #[arg(long, help = "Workspace directory to restore (defaults to cwd)")]
        cwd: Option<String>,
    },
    #[command(about = "Delete a snapshot")]
    Delete {
        #[arg(help = "Snapshot id")]
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct PreviewArgs {
    #[command(subcommand)]
    pub action: Option<PreviewAction>,
}

#[derive(Subcommand, Debug)]
pub enum PreviewAction {
    #[command(about = "List live previews")]
    List,
    #[command(about = "Start a dev server preview and print its URL")]
    Start {
        #[arg(help = "Dev server command to run")]
        command: String,
        #[arg(
            long,
            help = "Port the server listens on (detected from output when omitted)"
        )]
        port: Option<u16>,
        #[arg(long, help = "Optional preview name")]
        name: Option<String>,
        #[arg(long, help = "Working directory (defaults to cwd)")]
        cwd: Option<PathBuf>,
        #[arg(
            long,
            default_value_t = 20,
            help = "Seconds to wait for the server to listen"
        )]
        timeout: u64,
    },
    #[command(about = "Stop a preview")]
    Stop {
        #[arg(help = "Preview id")]
        id: String,
    },
    #[command(about = "Show recent output from a preview server")]
    Output {
        #[arg(help = "Preview id")]
        id: String,
        #[arg(long, default_value_t = 40, help = "Lines of output")]
        lines: usize,
    },
}

#[derive(Args, Debug)]
pub struct HooksArgs {
    #[command(subcommand)]
    pub action: Option<HooksAction>,
}

#[derive(Args, Debug)]
pub struct UpdateArgs {
    #[arg(
        long = "check",
        visible_alias = "check-only",
        help = "Only check for a newer release"
    )]
    pub check: bool,
    #[arg(
        long,
        value_name = "CHANNEL",
        help = "Release channel: stable, beta, or nightly (overrides general.update_channel)"
    )]
    pub channel: Option<String>,
}

#[derive(Args, Debug)]
pub struct UsageArgs {
    #[arg(
        long,
        default_value_t = 7,
        help = "Days to include in the daily breakdown"
    )]
    pub days: u64,
    #[arg(long, help = "Emit usage totals as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct StatsArgs {
    #[arg(
        long,
        default_value_t = 30,
        help = "Days to include in the spend and token analytics"
    )]
    pub days: u64,
    #[arg(long, help = "Emit the analytics as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct AuditArgs {
    #[arg(long, help = "Emit the audit result as JSON")]
    pub json: bool,
    #[arg(
        long,
        help = "Attempt to fix vulnerabilities automatically (npm audit fix, cargo audit fix)"
    )]
    pub fix: bool,
    #[arg(long, help = "Override the dependency audit command")]
    pub command: Option<String>,
}

#[derive(Args, Debug)]
pub struct HealthArgs {
    #[arg(help = "Repository paths to inspect (defaults to the current directory)")]
    pub paths: Vec<PathBuf>,
    #[arg(
        long,
        default_value_t = 90,
        help = "Days for hotspot and dependency age analysis"
    )]
    pub days: u64,
    #[arg(
        long,
        default_value_t = 10,
        help = "Maximum hotspots to list per repository"
    )]
    pub limit: usize,
    #[arg(long, help = "Skip the open issue query")]
    pub no_issues: bool,
    #[arg(long, help = "Emit the health report as JSON")]
    pub json: bool,
    #[arg(long, help = "Render a self-contained HTML dashboard")]
    pub html: bool,
}

#[derive(Args, Debug)]
pub struct WorklogArgs {
    #[command(subcommand)]
    pub action: Option<WorklogAction>,
}

#[derive(Subcommand, Debug)]
pub enum WorklogAction {
    #[command(about = "Start a timer for a task")]
    Start {
        #[arg(help = "Task description")]
        task: String,
        #[arg(long, help = "Session id to attribute time to")]
        session: Option<String>,
    },
    #[command(about = "Stop the running timer and record the entry")]
    Stop,
    #[command(about = "Log a completed entry without a timer")]
    Add {
        #[arg(help = "Task description")]
        task: String,
        #[arg(long, help = "Duration in minutes")]
        minutes: f64,
        #[arg(long, help = "Session id to attribute time to")]
        session: Option<String>,
        #[arg(long, help = "Optional note")]
        note: Option<String>,
    },
    #[command(about = "List worklog entries")]
    List {
        #[arg(long, help = "Only entries for this session")]
        session: Option<String>,
        #[arg(long, help = "Only entries whose task contains this text")]
        task: Option<String>,
        #[arg(long, help = "Only entries ended within the last N days")]
        since: Option<u64>,
        #[arg(long, help = "Emit entries as JSON")]
        json: bool,
    },
    #[command(about = "Show totals by task and session")]
    Summary {
        #[arg(long, help = "Only entries for this session")]
        session: Option<String>,
        #[arg(long, help = "Only entries whose task contains this text")]
        task: Option<String>,
        #[arg(long, help = "Only entries ended within the last N days")]
        since: Option<u64>,
        #[arg(long, help = "Emit the summary as JSON")]
        json: bool,
    },
    #[command(about = "Show the running timer")]
    Status,
}

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct DashboardArgs {
    #[command(subcommand)]
    pub action: Option<DashboardAction>,
    #[arg(help = "Repository paths to show side by side (defaults to the current directory)")]
    pub paths: Vec<PathBuf>,
    #[arg(
        long,
        default_value_t = 90,
        help = "Days for hotspot, activity, and dependency age analysis"
    )]
    pub days: u64,
    #[arg(
        long,
        default_value_t = 5,
        help = "Maximum hotspots to list per workspace"
    )]
    pub limit: usize,
    #[arg(
        long,
        default_value_t = 10,
        help = "Maximum sessions to list overall and per workspace"
    )]
    pub session_limit: usize,
    #[arg(long, help = "Skip the open issue query")]
    pub no_issues: bool,
    #[arg(long, help = "Emit the dashboard as JSON")]
    pub json: bool,
    #[arg(long, help = "Render a self-contained HTML dashboard")]
    pub html: bool,
}

#[derive(Args, Debug)]
pub struct UpgradesArgs {
    #[arg(long, help = "Emit upgrade proposals as JSON")]
    pub json: bool,
    #[arg(
        long,
        help = "Apply safe upgrades (or all with --all) and run project tests"
    )]
    pub apply: bool,
    #[arg(long, help = "Include risky major upgrades when applying")]
    pub all: bool,
    #[arg(
        long = "package",
        help = "Only propose or apply this package (repeatable)"
    )]
    pub packages: Vec<String>,
    #[arg(long, help = "Command timeout in milliseconds")]
    pub timeout: Option<u64>,
}

#[derive(Subcommand, Debug)]
pub enum DashboardAction {
    #[command(about = "Serve a local-only web dashboard on 127.0.0.1")]
    Serve(DashboardServeArgs),
}

#[derive(Args, Debug)]
pub struct DashboardServeArgs {
    #[arg(long, default_value_t = 8788, help = "Port to bind on 127.0.0.1")]
    pub port: u16,
    #[arg(long, help = "Access token (generated per run when omitted)")]
    pub token: Option<String>,
    #[arg(
        long,
        default_value_t = 30,
        help = "Days for cost analytics and activity"
    )]
    pub days: u64,
    #[arg(
        long,
        default_value_t = 10,
        help = "Maximum saved sessions to list and inspect"
    )]
    pub session_limit: usize,
    #[arg(long, help = "Skip open issue queries in the repo health card")]
    pub no_issues: bool,
    #[arg(long, help = "Print the dashboard URL and exit without serving")]
    pub print_url: bool,
}

#[derive(Subcommand, Debug)]
pub enum MemoryAction {
    #[command(about = "Add a memory entry")]
    Add {
        #[arg(help = "Memory text")]
        text: Vec<String>,
        #[arg(long, help = "Store in project memory instead of global")]
        project: bool,
    },
    #[command(about = "Remove a memory entry by index or text")]
    Remove {
        #[arg(help = "Entry index from `tipple memory` or its text")]
        target: Vec<String>,
    },
}

#[derive(Args, Debug)]
pub struct MemoryArgs {
    #[command(subcommand)]
    pub action: Option<MemoryAction>,
}

#[derive(Subcommand, Debug)]
pub enum KnowledgeAction {
    #[command(about = "Add a knowledge entry")]
    Add {
        #[arg(help = "Knowledge text")]
        text: Vec<String>,
        #[arg(long = "tag", help = "Attach a tag to the entry")]
        tag: Vec<String>,
        #[arg(long, help = "Reference file or URL the fact came from")]
        source: Option<String>,
    },
    #[command(about = "Search knowledge entries")]
    Search {
        #[arg(help = "Search query")]
        query: Vec<String>,
        #[arg(long, default_value_t = 8, help = "Maximum number of results")]
        limit: usize,
    },
    #[command(about = "Remove a knowledge entry by id, text, or substring")]
    Remove {
        #[arg(help = "Entry id, text, or substring")]
        target: Vec<String>,
    },
    #[command(about = "Ingest repository docs and notes into knowledge")]
    Ingest {
        #[arg(
            long,
            help = "Root directory to scan; defaults to the current directory"
        )]
        path: Option<PathBuf>,
    },
}

#[derive(Args, Debug)]
pub struct KnowledgeArgs {
    #[command(subcommand)]
    pub action: Option<KnowledgeAction>,
    #[arg(
        long,
        global = true,
        help = "Use global knowledge instead of project knowledge"
    )]
    pub global: bool,
    #[arg(long, global = true, help = "Emit output as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct InitArgs {
    #[arg(default_value = ".", help = "Project directory to initialize")]
    pub path: PathBuf,
    #[arg(long, help = "Initialize global configuration instead of a project")]
    pub global: bool,
    #[arg(long, help = "Overwrite existing template files")]
    pub force: bool,
    #[arg(
        long,
        help = "Ask for provider, model, policy preset, and workspace, then write the config"
    )]
    pub wizard: bool,
}

#[derive(Args, Debug)]
pub struct ProviderArgs {
    #[command(subcommand)]
    pub action: Option<ProviderAction>,
}

#[derive(Subcommand, Debug)]
pub enum ProviderAction {
    #[command(about = "Probe each configured provider for latency, model list, and quota")]
    Status {
        #[arg(help = "Only probe this provider")]
        provider: Option<String>,
        #[arg(long, help = "Print the probe result as JSON")]
        json: bool,
        #[arg(
            long,
            default_value_t = crate::provider_commands::DEFAULT_TIMEOUT_MS,
            help = "Give up on a provider that does not answer within this many milliseconds"
        )]
        timeout_ms: u64,
    },
}

#[derive(Args, Debug)]
pub struct LocalArgs {
    #[command(subcommand)]
    pub action: Option<LocalAction>,
}

#[derive(Subcommand, Debug)]
pub enum LocalAction {
    #[command(about = "Probe the local model server and show GPU offload settings")]
    Status {
        #[arg(long, help = "Print the status as JSON")]
        json: bool,
    },
    #[command(about = "Start the local server with the configured GPU offload flags")]
    Launch {
        #[arg(long, help = "Print the server command without starting it")]
        dry_run: bool,
    },
    #[command(about = "Point the default provider and model at the local server")]
    Use,
}

#[derive(Args, Debug)]
pub struct ConventionsArgs {
    #[arg(long, help = "Write the conventions block into TIPPLE.md")]
    pub apply: bool,
    #[arg(long, help = "Emit the discovered conventions as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct MigrateArgs {
    #[arg(
        long,
        help = "Import into the global config directory instead of this project"
    )]
    pub global: bool,
    #[arg(long, help = "Write the changes (dry run by default)")]
    pub apply: bool,
    #[arg(long, help = "Overwrite existing TIPPLE.md and config values")]
    pub force: bool,
    #[arg(long, help = "Emit the report as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct DoctorArgs {
    #[arg(
        long,
        help = "Repair safe config values and create missing state directories"
    )]
    pub fix: bool,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    #[command(about = "Replay a recorded session fixture offline")]
    Replay(ReplayArgs),
    #[command(about = "Inspect and resolve merge conflicts")]
    Conflicts(ConflictsArgs),
    #[command(about = "Initialize project or global Tipple files")]
    Init(InitArgs),
    #[command(
        about = "Import CLAUDE.md, Cursor, AGENTS.md, Codex, and Copilot files into TIPPLE.md and config"
    )]
    Migrate(MigrateArgs),
    #[command(about = "Discover repository conventions and write them into TIPPLE.md")]
    Conventions(ConventionsArgs),
    #[command(about = "Run a prompt in one shot")]
    Run(RunArgs),
    #[command(about = "Start a line-based interactive chat without the full TUI")]
    Chat(ChatArgs),
    #[command(about = "List available models")]
    Models(ModelsArgs),
    #[command(about = "Probe provider health: latency, model list, and quota")]
    Provider(ProviderArgs),
    #[command(about = "Manage provider authentication")]
    Auth(AuthArgs),
    #[command(about = "List, search, export, import, or prune saved sessions")]
    Sessions(SessionsArgs),
    #[command(about = "Commit, push, and open a pull request for workspace changes")]
    Pr(PrArgs),
    #[command(about = "Watch pull request CI checks and attempt fixes on failure")]
    Ci(CiArgs),
    #[command(about = "List, show, create, comment, label, assign, or close issues")]
    Issue(IssueArgs),
    #[command(about = "Pick an issue, plan it, implement it, test it, and open a pull request")]
    Ship(ShipArgs),
    #[command(about = "Scan staged changes for secrets, then commit")]
    Commit(CommitArgs),
    #[command(about = "Show or configure commit signing (SSH or GPG)")]
    Signing(SigningArgs),
    #[command(about = "Check GitHub branch protection for the current branch")]
    Protect(ProtectArgs),
    #[command(about = "Generate a changelog section from git commits")]
    Changelog(ChangelogArgs),
    #[command(about = "Compare public API between two git refs and suggest a version bump")]
    Semver(SemverArgs),
    #[command(about = "Draft a release: bump the version, update the changelog, tag")]
    Release(ReleaseArgs),
    #[command(about = "Show usage totals by day, model, and provider")]
    Usage(UsageArgs),
    #[command(about = "Show cost analytics: spend, tokens, and models over time")]
    Stats(StatsArgs),
    #[command(
        about = "Audit dependencies for known vulnerabilities (cargo audit, npm audit, pip-audit)"
    )]
    Audit(AuditArgs),
    #[command(
        about = "Show repository health: tests, coverage, dependencies, issues, and hotspots"
    )]
    Health(HealthArgs),
    #[command(
        about = "Show several workspaces side by side: health, activity, spend, and sessions"
    )]
    Dashboard(DashboardArgs),
    #[command(
        about = "Propose dependency upgrades grouped into safe and risky, with changelog and advisory summaries, and apply them"
    )]
    Upgrades(UpgradesArgs),
    #[command(about = "Track time per session and task")]
    Worklog(WorklogArgs),
    #[command(about = "List, add, or remove persistent memory entries")]
    Memory(MemoryArgs),
    #[command(about = "Add, search, remove, or ingest project knowledge")]
    Knowledge(KnowledgeArgs),
    #[command(about = "Check for and apply updates")]
    Update(UpdateArgs),
    #[command(about = "Show, validate, migrate, set, or unset configuration")]
    Config(ConfigArgs),
    #[command(about = "List, add, remove, or test MCP servers")]
    Mcp(McpArgs),
    #[command(about = "Inspect or launch a local Ollama or llama.cpp model server")]
    Local(LocalArgs),
    #[command(about = "List or show built-in and user-defined agents")]
    Agent(AgentArgs),
    #[command(about = "List or show prompt snippets")]
    Snippets(SnippetsArgs),
    #[command(about = "List, show, or run saved HTTP requests")]
    Http(HttpArgs),
    #[command(about = "Diagnose the installation and environment")]
    Doctor(DoctorArgs),
    #[command(about = "Inspect lifecycle hooks")]
    Hooks(HooksArgs),
    #[command(about = "List or revert file checkpoints")]
    Undo(UndoArgs),
    #[command(
        name = "policy",
        about = "Show the merged [policy] layers, diff what they change, or dry-run one action"
    )]
    Policy(PolicyCheckArgs),
    #[command(
        name = "undo-tree",
        about = "List, diff, and restore workspace files to any earlier turn"
    )]
    UndoTree(UndoTreeArgs),
    #[command(
        about = "List session turns or rewind the workspace and conversation to an earlier turn"
    )]
    Rewind(RewindArgs),
    #[command(
        name = "revert",
        about = "List session messages or revert the conversation and workspace files to an earlier message"
    )]
    Revert(RevertArgs),
    #[command(about = "Create, list, restore, or delete workspace snapshots")]
    Snapshot(SnapshotArgs),
    #[command(about = "Start and manage live preview dev servers")]
    Preview(PreviewArgs),
    #[command(about = "Bisect git history to find the commit that introduced a failure")]
    Bisect(BisectArgs),
    #[command(about = "List, show, install, remove, or update skills")]
    Skills(SkillsArgs),
    #[command(about = "List, install, remove, enable, or disable plugins")]
    Plugins(PluginsArgs),
    #[command(about = "Serve canned HTTP responses from a route table")]
    Mock(MockArgs),
    #[command(about = "List and run eval suites for regression testing")]
    Eval(EvalArgs),
    #[command(about = "Run commands in Docker, devcontainer, or SSH targets")]
    Remote(RemoteArgs),
    #[command(about = "Benchmark models on your repo's eval tasks and pick a route per role")]
    Bench(BenchArgs),
    #[command(
        about = "Time hot paths against a stored baseline and profile the hottest functions"
    )]
    Perf(PerfArgs),
    #[command(about = "Search code semantically with a local index")]
    Search(SearchArgs),
    #[command(about = "Search the tree-sitter symbol and content index")]
    CodeSearch(CodeSearchArgs),
    #[command(about = "List built-in and custom themes")]
    Themes(ThemesArgs),
    #[command(about = "Run git commands in the workspace")]
    Git(GitArgs),
    #[command(about = "List, show, follow, wait for, or kill background jobs")]
    Jobs(JobsArgs),
    #[command(about = "Map the repository: ranked files with their symbols and dependencies")]
    Map(MapArgs),
    #[command(name = "audit-log", about = "Read the tool-call audit log")]
    AuditLog(AuditLogArgs),
    #[command(about = "Re-run a failing command and auto-fix until it passes")]
    Watch(WatchArgs),
    #[command(about = "Shared task board and merge queue for parallel agents")]
    Swarm(SwarmArgs),
    #[command(
        name = "impact",
        about = "Map changed files to the tests likely to be affected"
    )]
    Impact(ImpactArgs),
    #[command(about = "Rank files by churn times complexity from git history")]
    Hotspots(HotspotsArgs),
    #[command(
        name = "failure-log",
        about = "Map a stack trace or CI log back to source files and likely culprits"
    )]
    FailureLog(FailureLogArgs),
    #[command(
        name = "crash-report",
        about = "Show, locate, or list the local crash reports written on panic"
    )]
    CrashReport(CrashReportArgs),
    #[command(about = "Inspect the safeguard policy, check text, and read its audit log")]
    Safeguard(SafeguardArgs),
    #[command(about = "List and inspect configured agent teams")]
    Team(TeamArgs),
    #[command(about = "List, show, or run environment recipes from .tippletree/env.md")]
    Env(EnvArgs),
    #[command(
        about = "Inspect the per-repository container environment and run commands inside it"
    )]
    Container(ContainerArgs),
    #[command(about = "Inspect or clear local telemetry events")]
    Telemetry(TelemetryArgs),
    #[command(about = "Create a redacted diagnostic bug bundle")]
    Bug(BugArgs),
    #[command(about = "Attach to a running session from another terminal")]
    Attach(AttachArgs),
    #[command(about = "Run the second-opinion review gate on the working-tree diff")]
    Review(ReviewArgs),
    #[command(about = "Show the repository review checklist from .tipple/review.md")]
    Checklist(ChecklistArgs),
    #[command(about = "Inspect databases, run read-only queries, and draft migrations")]
    Db(DbArgs),
    #[command(about = "Summarize recorded approvals and suggest policy rules from repeated ones")]
    Approvals(ApprovalsArgs),
    #[command(about = "Explain the last failed shell command and propose a corrected command")]
    FixLast(FixLastArgs),
    #[command(about = "Record a failed shell command for `tipple fix-last`")]
    RecordLast(RecordLastArgs),
    #[command(about = "Print the shell hook that records failed commands for `tipple fix-last`")]
    ShellHook {
        #[arg(help = "Shell to print the hook for: bash, zsh, or fish")]
        shell: String,
    },
    #[command(
        about = "Explain the repository layout, languages, entry points, and build/test commands"
    )]
    Explain(ExplainArgs),
    #[command(about = "Run the tests that cover changed files, or loop on coverage gaps")]
    Test(TestArgs),
    #[command(about = "Write tests for the least-covered code using coverage gaps")]
    Testgen(TestgenArgs),
    #[command(about = "Start the JSON-RPC app-server on stdin/stdout")]
    Serve(ServeArgs),
    #[command(about = "List or set TUI keybindings")]
    Keys(KeysArgs),
    #[command(about = "Write brand-styled diagram, report, changelog, and PDF artifacts")]
    Artifacts(artifact_commands::ArtifactsArgs),
    #[command(about = "Generate the reference docs and check them for drift")]
    Docs(DocsArgs),
    #[command(about = "List and run tree-sitter migration recipes")]
    Codemod(codemod_commands::CodemodArgs),
    #[command(about = "Send a desktop terminal notification with an optional bell")]
    Notify(NotifyArgs),
    #[command(about = "Sync settings and sessions across machines through a git remote")]
    Sync(SyncArgs),
    #[command(
        about = "Create and use a shared team workspace for sessions, memory, and permissions"
    )]
    Workspace(WorkspaceArgs),
    #[command(about = "List, validate, or scaffold TOML-defined custom tools")]
    Tools(ToolsArgs),
    #[command(about = "Run one prompt across several repositories with linked pull requests")]
    Multi(MultiArgs),
    #[command(about = "Generate shell completions")]
    Completions {
        #[arg(help = "Target shell")]
        shell: Shell,
    },
    #[command(about = "Print or install man pages for tipple and its subcommands")]
    Man(ManArgs),
}

#[derive(Args, Debug)]
pub struct NotifyArgs {
    #[arg(
        long,
        value_name = "TITLE",
        help = "Notification title (default Tipple)"
    )]
    pub title: Option<String>,
    #[arg(help = "Notification body")]
    pub message: Vec<String>,
    #[arg(long, help = "Skip the terminal bell")]
    pub no_bell: bool,
}

#[derive(Args, Debug)]
pub struct DocsArgs {
    #[command(subcommand)]
    pub action: Option<DocsAction>,
}

#[derive(Subcommand, Debug)]
pub enum DocsAction {
    #[command(about = "Write the generated reference docs into the docs directory")]
    Generate {
        #[arg(
            long,
            default_value = "docs",
            help = "Documentation directory to write into"
        )]
        dir: PathBuf,
        #[arg(
            long,
            help = "Report stale reference docs and exit 1 instead of writing them"
        )]
        check: bool,
    },
    #[command(
        about = "Report stale reference docs, broken links, and undocumented or unknown commands"
    )]
    Check {
        #[arg(
            long,
            default_value = "docs",
            help = "Documentation directory to check"
        )]
        dir: PathBuf,
        #[arg(long, help = "Emit the report as JSON")]
        json: bool,
    },
    #[command(about = "List the generated reference documents")]
    List,
    #[command(about = "Build a static HTML docs site from the markdown docs")]
    Site {
        #[arg(long, default_value = "docs", help = "Documentation directory to read")]
        dir: PathBuf,
        #[arg(
            long,
            default_value = "site",
            help = "Directory to write the HTML site into"
        )]
        out: PathBuf,
    },
}

#[derive(Args, Debug)]
pub struct SearchArgs {
    #[arg(help = "Query text")]
    pub query: Vec<String>,
    #[arg(
        long,
        help = "Run semantic search over the local index (default; kept for compatibility)"
    )]
    pub semantic: bool,
    #[arg(long, help = "Rebuild the semantic index from scratch")]
    pub rebuild: bool,
    #[arg(long, help = "Directory to search (defaults to the working directory)")]
    pub cwd: Option<PathBuf>,
    #[arg(long, help = "Maximum number of results")]
    pub limit: Option<usize>,
    #[arg(long, help = "Emit results as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct CodeSearchArgs {
    #[arg(help = "Query text")]
    pub query: Vec<String>,
    #[arg(long, help = "Rebuild the index from scratch")]
    pub rebuild: bool,
    #[arg(long, help = "Directory to search (defaults to the working directory)")]
    pub cwd: Option<PathBuf>,
    #[arg(long, help = "Maximum number of results")]
    pub limit: Option<usize>,
    #[arg(long, help = "Emit results as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ToolsArgs {
    #[command(subcommand)]
    pub action: Option<ToolsAction>,
}

#[derive(Subcommand, Debug)]
pub enum ToolsAction {
    #[command(about = "List custom tools from config and tool files")]
    List {
        #[arg(long, help = "Emit the tool list as JSON")]
        json: bool,
    },
    #[command(about = "Validate one tool file, or every discovered tool file")]
    Validate {
        #[arg(help = "Tool file to validate")]
        path: Option<PathBuf>,
    },
    #[command(about = "Write a template tool file into .tippletree/tools")]
    New {
        #[arg(help = "Tool name")]
        name: String,
        #[arg(long, help = "Directory to write into instead of .tippletree/tools")]
        dir: Option<PathBuf>,
    },
}

#[derive(Args, Debug)]
pub struct MultiArgs {
    #[arg(help = "Prompt sent to every repository")]
    pub prompt: Vec<String>,
    #[arg(
        long = "repo",
        help = "Manifest repository name or directory (repeatable; defaults to the manifest repos, then [multi_repo] repos)"
    )]
    pub repos: Vec<PathBuf>,
    #[arg(long, help = "Do not open pull requests after each run")]
    pub no_pr: bool,
    #[arg(long, help = "Emit the summary as JSON")]
    pub json: bool,
    #[arg(
        long,
        help = "List the repositories in the workspace manifest without running a prompt"
    )]
    pub list: bool,
    #[arg(
        long,
        value_name = "FILE",
        help = "Repository manifest (defaults to .tippletree/repos.toml in the workspace)"
    )]
    pub manifest: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct WorkspaceArgs {
    #[command(subcommand)]
    pub action: Option<WorkspaceAction>,
}

#[derive(Subcommand, Debug)]
pub enum WorkspaceAction {
    #[command(about = "Create a team workspace and point the config at it")]
    Init {
        #[arg(help = "Workspace name")]
        name: String,
        #[arg(long, help = "Directory to use instead of the default state folder")]
        dir: Option<PathBuf>,
    },
    #[command(about = "Show the team workspace and what it shares")]
    Status,
    #[command(about = "Copy a local session into the team workspace")]
    Share {
        #[arg(help = "Session id")]
        session: String,
    },
    #[command(about = "List sessions shared in the team workspace")]
    Sessions {
        #[arg(long, help = "Import the shared sessions into the local session store")]
        import: bool,
    },
    #[command(about = "List or add shared memory entries")]
    Memory {
        #[arg(long, help = "Add a shared memory entry")]
        add: Option<String>,
    },
    #[command(about = "Show or set the shared tool permissions")]
    Permissions {
        #[arg(help = "Tool name, or `default` for the fallback permission")]
        tool: Option<String>,
        #[arg(help = "Permission level: allow, ask, or deny")]
        level: Option<String>,
    },
    #[command(about = "Import shared sessions, memory, and permissions into this machine")]
    Apply,
    #[command(about = "List workspace members and their roles")]
    Members {
        #[command(subcommand)]
        action: Option<WorkspaceMembersAction>,
    },
}

#[derive(Subcommand, Debug)]
pub enum WorkspaceMembersAction {
    #[command(about = "Add a member with a role")]
    Add {
        #[arg(help = "Member name")]
        name: String,
        #[arg(help = "Role: owner, editor, or viewer")]
        role: String,
    },
    #[command(about = "Change a member's role")]
    Set {
        #[arg(help = "Member name")]
        name: String,
        #[arg(help = "Role: owner, editor, or viewer")]
        role: String,
    },
    #[command(about = "Remove a member")]
    Remove {
        #[arg(help = "Member name")]
        name: String,
    },
}

#[derive(Args, Debug)]
pub struct SyncArgs {
    #[command(subcommand)]
    pub action: Option<SyncAction>,
    #[arg(long, help = "Emit the sync summary as JSON")]
    pub json: bool,
}

#[derive(Subcommand, Debug)]
pub enum SyncAction {
    #[command(about = "Pull then push settings and sessions (default)")]
    Run,
    #[command(about = "Show the sync remote, branch, and pending changes")]
    Status,
    #[command(about = "Fetch the sync repository and apply remote changes")]
    Pull,
    #[command(about = "Send local settings and sessions to the sync repository")]
    Push,
    #[command(about = "Set the git remote used for sync")]
    Remote {
        #[arg(help = "Git URL of the settings and session sync repository")]
        url: String,
    },
    #[command(about = "Serve a sync hub that stores records for other machines")]
    Serve {
        #[arg(long, default_value = "8787", help = "Port to listen on")]
        port: u16,
        #[arg(
            long,
            help = "Bearer token clients must present (or TIPPLETREE_SYNC_TOKEN)"
        )]
        token: Option<String>,
        #[arg(long, help = "Directory that stores hub workspaces")]
        storage: Option<PathBuf>,
    },
    #[command(about = "Point this machine at a sync hub")]
    Connect {
        #[arg(help = "Hub URL, e.g. http://host:8787")]
        url: String,
        #[arg(help = "Bearer token for the hub")]
        token: String,
        #[arg(long, help = "Workspace name to sync with (default: default)")]
        workspace: Option<String>,
    },
    #[command(about = "Upload local settings and sessions to the sync hub")]
    Upload,
    #[command(about = "Download settings and sessions from the sync hub")]
    Download,
    #[command(about = "List the sync hub's records with their versions")]
    Records,
    #[command(about = "List the sync hub's conflict history")]
    Conflicts,
}

#[derive(Args, Debug)]
pub struct AttachArgs {
    #[arg(help = "Session id (omit to list live sessions)")]
    pub id: Option<String>,
    #[arg(
        long,
        help = "Web server URL for the session (defaults to the live registry)"
    )]
    pub url: Option<String>,
    #[arg(long, help = "Web server token (defaults to the live registry)")]
    pub token: Option<String>,
    #[arg(
        long,
        default_value = "attach",
        help = "Client label shown in the transcript"
    )]
    pub label: String,
}

#[derive(Args, Debug)]
pub struct RemoteArgs {
    #[command(subcommand)]
    pub action: Option<RemoteAction>,
}

#[derive(Subcommand, Debug)]
pub enum RemoteAction {
    #[command(about = "Show the configured remote target and available programs")]
    Status {
        #[arg(long, help = "Workspace directory (defaults to the working directory)")]
        cwd: Option<PathBuf>,
        #[arg(long, help = "Emit the status as JSON")]
        json: bool,
    },
    #[command(about = "Run a shell command on the configured remote target")]
    Run {
        #[arg(long, help = "Target override: local, docker, devcontainer, or ssh")]
        target: Option<String>,
        #[arg(long, help = "Working directory on the host workspace")]
        cwd: Option<PathBuf>,
        #[arg(long, help = "Timeout in milliseconds")]
        timeout_ms: Option<u64>,
        #[arg(long, help = "Emit the run result as JSON")]
        json: bool,
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            help = "Command to run"
        )]
        command: Vec<String>,
    },
    #[command(about = "Sync the workspace to the SSH remote root with rsync")]
    Sync {
        #[arg(long, help = "Workspace directory (defaults to the working directory)")]
        cwd: Option<PathBuf>,
        #[arg(long, help = "Emit the sync result as JSON")]
        json: bool,
    },
    #[command(about = "Copy files to or from the SSH host with scp")]
    Copy {
        #[arg(long, help = "Workspace directory (defaults to the working directory)")]
        cwd: Option<PathBuf>,
        #[arg(long, help = "Timeout in milliseconds")]
        timeout_ms: Option<u64>,
        #[arg(long, help = "Copy from the remote host to the local path")]
        from: bool,
        #[arg(long, help = "Emit the copy result as JSON")]
        json: bool,
        #[arg(help = "Source path (remote path with --from)")]
        source: String,
        #[arg(help = "Destination path (local path with --from)")]
        destination: String,
    },
}

#[derive(Args, Debug)]
pub struct ManArgs {
    #[arg(help = "Command path, e.g. `run` or `sessions export` (omit for tipple)")]
    pub command: Vec<String>,
    #[arg(
        long,
        help = "Write every man page into this directory as NAME.1 files"
    )]
    pub dir: Option<PathBuf>,
    #[arg(long, help = "List the names of every available man page")]
    pub list: bool,
}

#[derive(Args, Debug)]
pub struct GitArgs {
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        help = "Arguments passed to git"
    )]
    pub args: Vec<String>,
}

#[derive(Args, Debug)]
pub struct AuditLogArgs {
    #[command(subcommand)]
    pub action: Option<AuditLogAction>,
    #[arg(long, default_value_t = 20, help = "Maximum entries to show")]
    pub tail: usize,
    #[arg(long, help = "Emit raw entries as JSON")]
    pub json: bool,
    #[arg(long, help = "Only show entries for one tool")]
    pub tool: Option<String>,
    #[arg(long, help = "Check the hash chain and report broken records")]
    pub verify: bool,
    #[arg(
        long,
        help = "Write the chained log as JSONL to a file, or - for stdout"
    )]
    pub export: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum AuditLogAction {
    #[command(about = "Search audit entries by tool and time")]
    Search(AuditLogSearchArgs),
}

#[derive(Args, Debug)]
pub struct AuditLogSearchArgs {
    #[arg(long, default_value_t = 20, help = "Maximum entries to show")]
    pub tail: usize,
    #[arg(long, help = "Emit matching entries as JSON")]
    pub json: bool,
    #[arg(long, help = "Only show entries for one tool")]
    pub tool: Option<String>,
    #[arg(
        long,
        help = "Only show entries at or after this time (unix seconds, unix milliseconds, or a span like 30m, 2h, 7d)"
    )]
    pub since: Option<String>,
    #[arg(
        long,
        help = "Only show entries at or before this time (unix seconds, unix milliseconds, or a span like 30m, 2h, 7d)"
    )]
    pub until: Option<String>,
}

#[derive(Args, Debug)]
pub struct WatchArgs {
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        required = true,
        help = "Command to run and re-run until it passes"
    )]
    pub command: Vec<String>,
    #[arg(long, default_value_t = 3, help = "Maximum attempts")]
    pub max_attempts: usize,
    #[arg(long, default_value_t = 600, help = "Per-attempt timeout in seconds")]
    pub timeout_secs: u64,
    #[arg(
        long,
        value_name = "CMD",
        help = "Shell command that fixes the failure instead of the agent"
    )]
    pub fix: Option<String>,
    #[arg(long, help = "Do not run the agent to fix failures")]
    pub no_agent: bool,
    #[arg(long, help = "Watch workspace files and re-run the command on changes")]
    pub rerun: bool,
    #[arg(
        long,
        default_value_t = 300,
        help = "Debounce window in milliseconds before rerunning"
    )]
    pub debounce_ms: u64,
    #[arg(
        long,
        default_value_t = 250,
        help = "Filesystem poll interval in milliseconds"
    )]
    pub poll_ms: u64,
    #[arg(
        long,
        default_value_t = 0,
        help = "Stop after this many runs (0 = unlimited)"
    )]
    pub max_runs: usize,
    #[arg(long, help = "Clear the screen before each run")]
    pub clear: bool,
    #[arg(
        long,
        help = "Send a terminal notification when a run or the watch finishes"
    )]
    pub notify: bool,
}

#[derive(Args, Debug)]
pub struct SwarmArgs {
    #[command(subcommand)]
    pub action: Option<SwarmAction>,
}

#[derive(Subcommand, Debug)]
pub enum SwarmAction {
    #[command(about = "Show the shared task board")]
    Board {
        #[arg(long, help = "Emit the board as JSON")]
        json: bool,
    },
    #[command(about = "Add a task to the shared board")]
    Add {
        #[arg(help = "Task title")]
        title: String,
        #[arg(long, default_value = "", help = "Task description")]
        description: String,
        #[arg(long, help = "Agent claiming the task immediately")]
        owner: Option<String>,
        #[arg(long, help = "Branch the task is worked on")]
        branch: Option<String>,
    },
    #[command(about = "Claim a board task")]
    Claim {
        #[arg(help = "Board task id")]
        id: String,
        #[arg(long, help = "Agent claiming the task")]
        owner: String,
        #[arg(long, help = "Reassign a task claimed by another agent")]
        force: bool,
    },
    #[command(about = "Mark a board task done")]
    Done {
        #[arg(help = "Board task id")]
        id: String,
        #[arg(long, help = "Completion note")]
        notes: Option<String>,
    },
    #[command(about = "Release a board task back to open")]
    Release {
        #[arg(help = "Board task id")]
        id: String,
    },
    #[command(about = "Show the next open board task")]
    Next,
    #[command(about = "Show the merge queue")]
    Queue {
        #[arg(long, help = "Emit the queue as JSON")]
        json: bool,
    },
    #[command(about = "Add a branch to the merge queue")]
    Push {
        #[arg(help = "Branch to merge")]
        branch: String,
        #[arg(long, help = "Board task the branch finishes")]
        task: Option<String>,
        #[arg(long, help = "Agent that produced the branch")]
        owner: Option<String>,
    },
    #[command(about = "Merge queued branches into the current branch")]
    Merge {
        #[arg(long, help = "Merge at most one queued branch")]
        once: bool,
    },
    #[command(about = "Cancel a queued branch")]
    Cancel {
        #[arg(help = "Queue item id")]
        id: String,
    },
}

#[derive(Args, Debug)]
pub struct TeamArgs {
    #[command(subcommand)]
    pub action: Option<TeamAction>,
}

#[derive(Subcommand, Debug)]
pub enum TeamAction {
    #[command(about = "List configured agent teams and their members")]
    List {
        #[arg(long, help = "Emit the roster as JSON")]
        json: bool,
    },
    #[command(about = "Show one agent team in detail")]
    Show {
        #[arg(help = "Team name")]
        name: String,
    },
}

#[derive(Args, Debug)]
pub struct SafeguardArgs {
    #[command(subcommand)]
    pub action: Option<SafeguardAction>,
}

#[derive(Subcommand, Debug)]
pub enum SafeguardAction {
    #[command(about = "Show safeguard mode, exempt hosts, and audit log summary")]
    Status,
    #[command(about = "Check a command or prompt against the safeguard policy")]
    Check {
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            help = "Text to classify"
        )]
        text: Vec<String>,
        #[arg(long, help = "Check as a user prompt instead of a shell command")]
        prompt: bool,
        #[arg(
            long,
            help = "Scan untrusted text (repo, issue, or web content) for prompt injection"
        )]
        injection: bool,
        #[arg(long, help = "Emit the decision as JSON")]
        json: bool,
    },
    #[command(about = "Show the safeguard audit log")]
    Log {
        #[arg(long, default_value_t = 20, help = "Maximum entries to show")]
        tail: usize,
        #[arg(long, help = "Emit raw JSON lines")]
        json: bool,
    },
    #[command(about = "Classify outbound data transfers against the egress policy")]
    Egress {
        #[command(subcommand)]
        action: EgressAction,
    },
}

#[derive(Subcommand, Debug)]
pub enum EgressAction {
    #[command(about = "Check a shell command or URL for an outbound data transfer")]
    Check {
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            help = "Shell command to classify"
        )]
        command: Vec<String>,
        #[arg(long, help = "Classify a URL fetch instead of a shell command")]
        url: Option<String>,
        #[arg(long, help = "Emit the decision as JSON")]
        json: bool,
    },
}

#[derive(Args, Debug)]
pub struct ContainerArgs {
    #[command(subcommand)]
    pub action: Option<ContainerAction>,
}

#[derive(Subcommand, Debug)]
pub enum ContainerAction {
    #[command(about = "Show the repository container environment and runtime availability")]
    Status {
        #[arg(long, help = "Workspace directory (defaults to the working directory)")]
        cwd: Option<PathBuf>,
        #[arg(long, help = "Emit the status as JSON")]
        json: bool,
    },
    #[command(about = "Run a command inside a task container for this repository")]
    Run {
        #[arg(long, help = "Workspace directory (defaults to the working directory)")]
        cwd: Option<PathBuf>,
        #[arg(long, help = "Timeout in milliseconds")]
        timeout_ms: Option<u64>,
        #[arg(long, help = "Emit the run result as JSON")]
        json: bool,
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            help = "Command to run"
        )]
        command: Vec<String>,
    },
}

#[derive(Args, Debug)]
pub struct EnvArgs {
    #[command(subcommand)]
    pub action: Option<EnvAction>,
}

#[derive(Subcommand, Debug)]
pub enum EnvAction {
    #[command(about = "List environment recipes from .tippletree/env.md")]
    List,
    #[command(about = "Show one environment recipe")]
    Show {
        #[arg(help = "Recipe name")]
        name: String,
    },
    #[command(about = "Run one environment recipe in the workspace")]
    Run {
        #[arg(help = "Recipe name")]
        name: String,
        #[arg(long, help = "Print the commands without running them")]
        dry_run: bool,
    },
}

#[derive(Args, Debug)]
pub struct MapArgs {
    #[arg(help = "Subdirectory to map (defaults to the whole workspace)")]
    pub path: Option<PathBuf>,
    #[arg(long, default_value_t = 30, help = "Maximum files to show")]
    pub limit: usize,
    #[arg(long, default_value_t = 8, help = "Maximum symbols per file")]
    pub symbols: usize,
    #[arg(long, help = "Emit the map as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct FailureLogArgs {
    #[arg(help = "Log file to analyze (omit or use - for stdin)")]
    pub file: Option<PathBuf>,
    #[arg(
        long,
        default_value_t = 3,
        help = "Lines of source context around each frame"
    )]
    pub context: usize,
    #[arg(long, default_value_t = 3, help = "Maximum culprits to rank")]
    pub top: usize,
    #[arg(long, help = "Emit the report as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct CrashReportArgs {
    #[arg(
        long,
        help = "Print the path of the last crash report instead of its contents"
    )]
    pub path: bool,
    #[arg(
        long,
        help = "List recent crash reports newest first instead of printing one"
    )]
    pub list: bool,
    #[arg(long, default_value_t = 5, help = "How many reports --list shows")]
    pub limit: usize,
    #[arg(long, help = "Emit the report or the listing as JSON")]
    pub json: bool,
}

fn crash_report_command(args: CrashReportArgs) -> Output {
    let state_dir = tipple_config::paths().state_dir;
    let files = crate::logging::crash_files(&state_dir);
    if args.list {
        let limited: Vec<&PathBuf> = files.iter().take(args.limit.max(1)).collect();
        if args.json {
            let items: Vec<serde_json::Value> = limited
                .iter()
                .map(|path| {
                    serde_json::json!({
                        "path": path.display().to_string(),
                        "bytes": std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0),
                    })
                })
                .collect();
            return match serde_json::to_string_pretty(&items) {
                Ok(json) => Output::ok(format!("{json}\n")),
                Err(err) => Output::error(format!("tipple crash-report: {err}")),
            };
        }
        if limited.is_empty() {
            return Output::ok("no crash reports".to_string());
        }
        let lines: Vec<String> = limited
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        return Output::ok(lines.join("\n"));
    }
    let Some(path) = files.first() else {
        return Output::error("tipple crash-report: no crash report found".to_string());
    };
    if args.path {
        return Output::ok(path.display().to_string());
    }
    let report = match std::fs::read_to_string(path) {
        Ok(report) => report,
        Err(err) => {
            return Output::error(format!(
                "tipple crash-report: cannot read {}: {err}",
                path.display()
            ))
        }
    };
    if args.json {
        let value = serde_json::json!({
            "path": path.display().to_string(),
            "bytes": report.len(),
            "report": report,
        });
        return match serde_json::to_string_pretty(&value) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple crash-report: {err}")),
        };
    }
    Output::ok(report.trim_end().to_string())
}

#[derive(Args, Debug)]
pub struct TelemetryArgs {
    #[command(subcommand)]
    pub action: Option<TelemetryAction>,
}

#[derive(Subcommand, Debug)]
pub enum TelemetryAction {
    #[command(about = "Show local telemetry status and recent event counts")]
    Status,
    #[command(about = "Summarize local telemetry events")]
    Summary {
        #[arg(long, help = "Emit the summary as JSON")]
        json: bool,
    },
    #[command(about = "Delete recorded local telemetry events")]
    Clear,
}

#[derive(Args, Debug)]
pub struct BugArgs {
    #[command(subcommand)]
    pub action: Option<BugAction>,
}

#[derive(Subcommand, Debug)]
pub enum BugAction {
    #[command(about = "Write a redacted diagnostic bundle archive")]
    Bundle {
        #[arg(
            long,
            help = "Output archive path (default: <state dir>/bug-bundle.tar.gz)"
        )]
        out: Option<PathBuf>,
    },
}

#[derive(Args, Debug)]
pub struct ImpactArgs {
    #[arg(help = "Changed files to map (defaults to working-tree changes from git)")]
    pub files: Vec<String>,
    #[arg(long, help = "Emit the impact report as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct HotspotsArgs {
    #[arg(help = "Subdirectory to analyse (defaults to the whole workspace)")]
    pub path: Option<PathBuf>,
    #[arg(long, default_value_t = 90, help = "History window in days")]
    pub days: usize,
    #[arg(long, default_value_t = 20, help = "Maximum hotspots to show")]
    pub limit: usize,
    #[arg(long, help = "Emit the report as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct JobsArgs {
    #[command(subcommand)]
    pub action: Option<JobsAction>,
}

#[derive(Subcommand, Debug)]
pub enum JobsAction {
    #[command(about = "List background jobs")]
    List {
        #[arg(long, help = "Emit the jobs as JSON")]
        json: bool,
    },
    #[command(about = "Show one job's details and output tail")]
    Show {
        #[arg(help = "Job id")]
        id: String,
        #[arg(long, default_value_t = 30, help = "Output lines to show")]
        tail: usize,
        #[arg(long, help = "Emit the job and output tail as JSON")]
        json: bool,
    },
    #[command(about = "Follow a job's output until it finishes")]
    Attach {
        #[arg(help = "Job id")]
        id: String,
        #[arg(
            long,
            default_value_t = 20,
            help = "Output lines to show before following"
        )]
        lines: usize,
    },
    #[command(about = "Stop a running background job")]
    Kill {
        #[arg(help = "Job id")]
        id: String,
    },
    #[command(about = "Wait for a background job to finish")]
    Wait {
        #[arg(help = "Job id")]
        id: String,
        #[arg(long, default_value_t = 60, help = "Seconds to wait before giving up")]
        timeout: u64,
        #[arg(long, help = "Emit the job as JSON")]
        json: bool,
    },
    #[command(about = "Follow a job's log like tail -f, handling rotation")]
    Logs {
        #[arg(help = "Job id")]
        id: String,
        #[arg(long, default_value_t = 10, help = "Lines to print before following")]
        lines: usize,
    },
    #[command(about = "Wait for running jobs to finish and report each completion")]
    Watch {
        #[arg(long, default_value_t = 1000, help = "Poll interval in milliseconds")]
        interval_ms: u64,
        #[arg(long, help = "Emit a terminal notification for each finished job")]
        notify: bool,
        #[arg(long, help = "Report current state and return without waiting")]
        once: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

impl Output {
    fn ok(stdout: String) -> Self {
        Self {
            stdout,
            stderr: String::new(),
            code: 0,
        }
    }

    fn error(message: String) -> Self {
        Self {
            stdout: String::new(),
            stderr: format!("{message}\n"),
            code: 1,
        }
    }

    fn usage(message: String) -> Self {
        Self {
            stdout: String::new(),
            stderr: format!("{message}\n"),
            code: 2,
        }
    }
}

pub fn splash() -> String {
    format!(
        "{}\nTipple interactive terminal UI\nRun `tipple` in a terminal for the TUI, or `tipple --help` for available commands.",
        tipple_tui::banner()
    )
}

pub fn default_config_path() -> PathBuf {
    tipple_config::paths().config_file
}

pub fn format_models(
    catalogs: &[ProviderCatalog],
    default_provider: Option<&str>,
    default_model: Option<&str>,
    filter: Option<&str>,
) -> String {
    let mut out = String::new();
    let mut matched = false;
    for catalog in catalogs {
        if let Some(filter) = filter {
            if !catalog.provider.eq_ignore_ascii_case(filter) {
                continue;
            }
        }
        matched = true;
        let live = if catalog.live { " (live)" } else { "" };
        out.push_str(&format!("{}{live}\n", catalog.provider));
        for model in &catalog.models {
            let is_default = default_provider
                .map(|provider| provider.eq_ignore_ascii_case(&catalog.provider))
                .unwrap_or(false)
                && default_model
                    .map(|model_id| model_id == model.id)
                    .unwrap_or(false);
            let mark = if is_default { "*" } else { " " };
            let context = if model.context_window > 0 {
                format!("  {}k ctx", model.context_window / 1000)
            } else {
                String::new()
            };
            out.push_str(&format!("  {mark} {}{context}\n", model.id));
        }
    }
    if !matched {
        if let Some(filter) = filter {
            out.push_str(&format!("no models known for provider: {filter}\n"));
        } else {
            out.push_str("no models available — add a provider key with `tipple auth set <provider> <key>`\n");
        }
    }
    out
}

pub fn format_model_roles(
    config: &Config,
    session_provider: &str,
    session_model: &str,
    provider_names: &[String],
) -> String {
    let mut out = String::new();
    let session_label = format!("{session_provider}/{session_model}");
    out.push_str(&format!("Model roles (session {session_label})\n"));
    if !config.roles.enabled {
        out.push_str("  role routing is disabled; all work uses the session model\n");
        return out;
    }
    let names: std::collections::BTreeSet<String> = provider_names
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect();
    let fallbacks = &config.general.fallback_models;
    let roles = [
        ("planner", tipple_loop::ModelRole::Planner),
        ("coder", tipple_loop::ModelRole::Coder),
        ("summariser", tipple_loop::ModelRole::Summariser),
        ("subagent", tipple_loop::ModelRole::Subagent),
        ("reviewer", tipple_loop::ModelRole::Reviewer),
    ];
    for (name, role) in roles {
        let routes = tipple_loop::resolve_role_routes(
            &config.roles,
            fallbacks,
            session_provider,
            session_model,
            role,
            None,
            &names,
        );
        let Some(primary) = routes.first() else {
            continue;
        };
        let configured = match role {
            tipple_loop::ModelRole::Planner => config.roles.planner.model.is_some(),
            tipple_loop::ModelRole::Coder => config.roles.coder.model.is_some(),
            tipple_loop::ModelRole::Summariser => config.roles.summariser.model.is_some(),
            tipple_loop::ModelRole::Subagent => config.roles.subagent.model.is_some(),
            tipple_loop::ModelRole::Reviewer => config.roles.reviewer.model.is_some(),
        };
        let origin = if configured {
            ""
        } else if role == tipple_loop::ModelRole::Summariser
            && config.roles.cost_aware_summariser
            && primary.label() != session_label
        {
            " (cost-aware default)"
        } else if primary.label() == session_label {
            " (session fallback)"
        } else {
            ""
        };
        let reasoning = primary
            .reasoning_effort
            .as_deref()
            .map(|effort| format!(" · reasoning {effort}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "  {name:<10} {}{origin}{reasoning}\n",
            primary.label()
        ));
        if routes.len() > 1 {
            let chain: Vec<String> = routes[1..].iter().map(|route| route.label()).collect();
            out.push_str(&format!("             fallback: {}\n", chain.join(" -> ")));
        }
    }
    if !config.roles.tools.is_empty() {
        out.push_str("  tool overrides:\n");
        for (tool, role_config) in &config.roles.tools {
            let parsed = tipple_loop::resolve_role_routes(
                &config.roles,
                fallbacks,
                session_provider,
                session_model,
                tipple_loop::ModelRole::Subagent,
                Some(tool),
                &names,
            );
            if let Some(primary) = parsed.first() {
                let reasoning = role_config
                    .reasoning_effort
                    .as_deref()
                    .or(primary.reasoning_effort.as_deref())
                    .map(|effort| format!(" · reasoning {effort}"))
                    .unwrap_or_default();
                out.push_str(&format!("    {tool:<12} {}{reasoning}\n", primary.label()));
            }
        }
    }
    out
}

pub fn format_model_routes(
    config: &Config,
    session_provider: &str,
    session_model: &str,
    provider_names: &[String],
) -> String {
    let mut out = String::new();
    let session_label = format!("{session_provider}/{session_model}");
    out.push_str(&format!("Model routes (session {session_label})\n"));
    let names: std::collections::BTreeSet<String> = provider_names
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect();
    let fallbacks = &config.general.fallback_models;
    if config.routing.enabled && !config.routing.tiers.is_empty() {
        let tiers: Vec<String> = config.routing.tiers.keys().cloned().collect();
        out.push_str(&format!(
            "  policy tiers: {}{}\n",
            tiers.join(", "),
            config
                .routing
                .default_tier
                .as_deref()
                .map(|tier| format!(" (default: {tier})"))
                .unwrap_or_default()
        ));
    }
    let roles = [
        ("planner", tipple_loop::ModelRole::Planner),
        ("coder", tipple_loop::ModelRole::Coder),
        ("summariser", tipple_loop::ModelRole::Summariser),
        ("subagent", tipple_loop::ModelRole::Subagent),
        ("reviewer", tipple_loop::ModelRole::Reviewer),
    ];
    for (name, role) in roles {
        let decisions = tipple_loop::explain_role_routes(
            &config.roles,
            &config.routing,
            fallbacks,
            session_provider,
            session_model,
            role,
            None,
            &names,
        );
        let Some(primary) = decisions.first() else {
            continue;
        };
        out.push_str(&format!(
            "  {name:<10} {}  [{}]\n",
            primary.route.label(),
            primary.reason
        ));
        for decision in decisions.iter().skip(1) {
            out.push_str(&format!(
                "             fallback {}  [{}]\n",
                decision.route.label(),
                decision.reason
            ));
        }
    }
    let tool_names: std::collections::BTreeSet<String> = config
        .roles
        .tools
        .keys()
        .chain(config.routing.tool_tiers.keys())
        .cloned()
        .collect();
    if !tool_names.is_empty() {
        out.push_str("  tool routes:\n");
        for tool in tool_names {
            let decisions = tipple_loop::explain_role_routes(
                &config.roles,
                &config.routing,
                fallbacks,
                session_provider,
                session_model,
                tipple_loop::ModelRole::Subagent,
                Some(&tool),
                &names,
            );
            if let Some(primary) = decisions.first() {
                out.push_str(&format!(
                    "    {tool:<12} {}  [{}]\n",
                    primary.route.label(),
                    primary.reason
                ));
                for decision in decisions.iter().skip(1) {
                    out.push_str(&format!(
                        "                 fallback {}  [{}]\n",
                        decision.route.label(),
                        decision.reason
                    ));
                }
            }
        }
    }
    out
}

pub fn secret_reference_active(config: &tipple_config::SecretsConfig, reference: &str) -> bool {
    match tipple_config::parse_reference(reference) {
        Ok(query) => tipple_config::manager_allowed(config, query.manager()),
        Err(_) => false,
    }
}

pub fn auth_status_rows(
    config: &Config,
    lookup: &dyn Fn(&str) -> Option<String>,
    store: &dyn tipple_config::SecretStore,
) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for provider in known_providers() {
        let env_var = tipple_config::env_var_for_provider(provider);
        let env_set = lookup(&env_var)
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        let stored = tipple_config::lookup_api_key_in(store, provider)
            .ok()
            .flatten()
            .is_some();
        let config_set = config
            .providers
            .get(*provider)
            .and_then(|entry| entry.api_key.as_deref())
            .map(|key| !key.trim().is_empty())
            .unwrap_or(false);
        let source = if env_set {
            format!("env ({env_var})")
        } else if stored {
            format!("{} ({})", store.kind().label(), store.describe())
        } else if let Some(reference) = config
            .secrets
            .refs
            .get(*provider)
            .filter(|reference| secret_reference_active(&config.secrets, reference))
        {
            tipple_config::describe_reference(reference)
        } else if config_set {
            "config (plaintext; run `tipple auth migrate`)".to_string()
        } else if matches!(*provider, "ollama" | "llamacpp") {
            "not required (local server)".to_string()
        } else {
            "not set".to_string()
        };
        rows.push(((*provider).to_string(), source));
    }
    rows
}

pub fn format_auth_status(rows: &[(String, String)]) -> String {
    let mut out = String::new();
    for (provider, source) in rows {
        out.push_str(&format!("{provider:<12} {source}\n"));
    }
    out
}

pub fn format_config_report(path: &Path, exists: bool, config: &Config) -> String {
    let mut out = String::new();
    out.push_str(&format!("config: {}\n", path.display()));
    out.push_str(&format!(
        "exists: {}\n",
        if exists {
            "yes"
        } else {
            "no (defaults in use)"
        }
    ));
    out.push_str(&format!("theme: {}\n", config.general.theme));
    out.push_str(&format!(
        "default_provider: {}\n",
        config
            .general
            .default_provider
            .as_deref()
            .unwrap_or("(unset)")
    ));
    out.push_str(&format!(
        "default_model: {}\n",
        config.general.default_model.as_deref().unwrap_or("(unset)")
    ));
    out.push_str(&format!(
        "tools.default: {}\n",
        match config.tools.default {
            tipple_config::Permission::Allow => "allow",
            tipple_config::Permission::Ask => "ask",
            tipple_config::Permission::Deny => "deny",
        }
    ));
    if config.providers.is_empty() {
        out.push_str("providers: none configured\n");
    } else {
        for (name, entry) in &config.providers {
            let mut parts: Vec<&str> = Vec::new();
            if entry
                .api_key
                .as_deref()
                .map(|k| !k.trim().is_empty())
                .unwrap_or(false)
            {
                parts.push("key set");
            }
            if entry.base_url.is_some() {
                parts.push("base_url");
            }
            if parts.is_empty() {
                parts.push("empty");
            }
            out.push_str(&format!("providers: {name} ({})\n", parts.join(", ")));
        }
    }
    out
}

pub fn launch_tui() -> Output {
    match tipple_tui::run() {
        Ok(()) => Output {
            stdout: String::new(),
            stderr: String::new(),
            code: 0,
        },
        Err(err) => Output::error(format!("tipple: failed to start TUI: {err}")),
    }
}

fn with_runtime<F>(future: F) -> Output
where
    F: std::future::Future<Output = Output>,
{
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime.block_on(future),
        Err(err) => Output::error(format!("tipple: failed to start runtime: {err}")),
    }
}

pub fn friendly_error_output(message: &str, provider: Option<&str>, verbose: bool) -> Output {
    let error = tipple_tui::errors::classify_error(message, provider);
    let mut stderr = format!("tipple: {}\n", error.one_line());
    if verbose && !error.raw.trim().is_empty() {
        stderr.push_str(&format!("detail: {}\n", error.raw.trim()));
    }
    Output {
        stdout: String::new(),
        stderr,
        code: error.class.exit_code(),
    }
}

fn load_config() -> Result<Config, Output> {
    tipple_config::load().map_err(|err| Output::error(format!("tipple: {err}")))
}

async fn chat_command(args: ChatArgs, agent: Option<String>, demo: bool) -> Output {
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let store = tipple_session::SessionStore::default_store();
    let (resumed_state, resumed_session) = match &args.resume {
        Some(id) => {
            let state = match store.resume(id) {
                Ok(state) => state,
                Err(err) => return Output::error(format!("tipple: cannot resume {id}: {err}")),
            };
            let session = match store.open(id) {
                Ok(session) => session,
                Err(err) => return Output::error(format!("tipple: cannot resume {id}: {err}")),
            };
            (Some(state), Some(std::sync::Arc::new(session)))
        }
        None => (None, None),
    };
    let restored_agent = agent.clone().or_else(|| {
        resumed_state
            .as_ref()
            .and_then(|state| state.agent_mode.clone())
    });
    let selection = match resolve_agent(&cwd, restored_agent.as_deref()) {
        Ok(selection) => selection,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    let selection = with_read_only(selection, args.read_only);
    let (provider_name, provider, model) = if demo {
        (
            tipple_tui::demo::DEMO_PROVIDER.to_string(),
            std::sync::Arc::new(tipple_tui::demo::DemoProvider)
                as std::sync::Arc<dyn tipple_provider::Provider>,
            tipple_tui::demo::DEMO_MODEL.to_string(),
        )
    } else {
        let registry = tipple_provider::ProviderRegistry::from_config(&config);
        let available = registry.names();
        let provider_name = select_provider(
            &config,
            &available,
            args.provider.as_deref().or(selection.provider.as_deref()),
        );
        let provider = match registry.resolve(&provider_name) {
            Ok(provider) => provider,
            Err(err) => {
                return friendly_error_output(&err.to_string(), Some(&provider_name), false)
            }
        };
        let model = args
            .model
            .clone()
            .or_else(|| selection.model.clone())
            .or_else(|| {
                resumed_state
                    .as_ref()
                    .map(|state| state.model.clone())
                    .filter(|model| !model.trim().is_empty())
            })
            .unwrap_or_else(|| select_model(&config, &provider_name, None));
        (provider_name, provider, model)
    };
    let max_turns = chat::default_max_turns(args.max_turns);
    let (session, history) = match resumed_session {
        Some(session) => {
            let state = resumed_state.unwrap_or_else(|| {
                store
                    .resume(session.id())
                    .unwrap_or_else(|_| tipple_session::SessionState {
                        schema_version: tipple_session::SESSION_SCHEMA_VERSION,
                        id: session.id().to_string(),
                        created_at: 0,
                        updated_at: 0,
                        cwd: cwd.display().to_string(),
                        model: model.clone(),
                        parent_id: None,
                        origin_id: None,
                        label: None,
                        title: None,
                        agent_mode: None,
                        tags: Vec::new(),
                        pinned: false,
                        folder: None,
                        bookmarks: Vec::new(),
                        messages: Vec::new(),
                        todos: Vec::new(),
                        usage: Default::default(),
                        cost_usd: None,
                    })
            });
            let _ = session.set_agent_mode(&selection.name);
            (Some(session), state.messages)
        }
        None => {
            let session = match store.create(cwd.display().to_string(), model.clone()) {
                Ok(session) => session,
                Err(err) => return Output::error(format!("tipple: cannot create session: {err}")),
            };
            let _ = session.set_agent_mode(&selection.name);
            (Some(std::sync::Arc::new(session)), Vec::new())
        }
    };
    let commands = tipple_config::CommandLoader::from_env(&cwd).resolver();
    let mut runtime = chat::ChatRuntime {
        config,
        cwd,
        provider_name,
        provider,
        model,
        max_turns,
        read_only: args.read_only,
        agent: selection,
        commands,
        store,
        session,
        history,
    };
    let session_label = runtime
        .session
        .as_ref()
        .map(|session| session.id().to_string())
        .unwrap_or_else(|| "(none)".to_string());
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    let _ = writeln!(
        stdout,
        "Tipple chat · session {session_label} · model {} · agent {}",
        runtime.model, runtime.agent.name
    );
    let _ = writeln!(stdout, "Type /help for commands, Ctrl+D to exit.\n");
    let _ = stdout.flush();
    let mut stdin = io::stdin().lock();
    let code = chat::run_chat_loop(&mut runtime, &mut stdin, &mut stdout, &mut stderr, true).await;
    Output {
        stdout: String::new(),
        stderr: String::new(),
        code,
    }
}

fn format_jobs_elapsed(ms: u64) -> String {
    let secs = ms / 1000;
    if secs < 60 {
        format!("{}.{}s", secs, (ms % 1000) / 100)
    } else if secs < 3600 {
        format!("{}m{}s", secs / 60, secs % 60)
    } else {
        format!("{}h{}m", secs / 3600, (secs % 3600) / 60)
    }
}

fn format_jobs_list(records: &[tipple_jobs::JobRecord]) -> String {
    if records.is_empty() {
        return "no background jobs".to_string();
    }
    let now = tipple_jobs::now_ms();
    let mut lines = vec![format!(
        "{:<22} {:<12} {:<8} {:<8} {}",
        "ID", "STATUS", "ELAPSED", "PID", "COMMAND"
    )];
    for record in records {
        let status = match record.status {
            tipple_jobs::JobStatus::Exited => match record.exit_code {
                Some(code) => format!("exited({code})"),
                None => "exited".to_string(),
            },
            other => other.label().to_string(),
        };
        lines.push(format!(
            "{:<22} {:<12} {:<8} {:<8} {}",
            record.id,
            status,
            format_jobs_elapsed(record.elapsed_ms(now)),
            record.pid,
            record.command
        ));
    }
    lines.join("\n")
}

fn format_job_show(record: &tipple_jobs::JobRecord, output_tail: &str) -> String {
    let now = tipple_jobs::now_ms();
    let status = match record.status {
        tipple_jobs::JobStatus::Exited => match record.exit_code {
            Some(code) => format!("exited (code {code})"),
            None => "exited".to_string(),
        },
        other => other.label().to_string(),
    };
    let mut text = format!(
        "id: {}\nstatus: {}\ncommand: {}\ncwd: {}\npid: {}\nelapsed: {}\nlog: {}\n",
        record.id,
        status,
        record.command,
        record.cwd,
        record.pid,
        format_jobs_elapsed(record.elapsed_ms(now)),
        record.log_path
    );
    if output_tail.trim().is_empty() {
        text.push_str("output: (empty)");
    } else {
        text.push_str("--- output ---\n");
        text.push_str(output_tail.trim_end_matches('\n'));
    }
    text
}

fn tail_job_lines(raw: &str, lines: usize) -> String {
    let all: Vec<&str> = raw.lines().collect();
    let start = all.len().saturating_sub(lines.max(1));
    all[start..].join("\n")
}

fn attach_job(registry: &tipple_jobs::JobRegistry, id: &str, lines: usize) -> Output {
    match registry.get(id) {
        Ok(Some(_)) => {}
        Ok(None) => return Output::error(format!("tipple jobs: no background job with id {id}")),
        Err(err) => return Output::error(format!("tipple jobs: {err}")),
    }
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    let raw = match registry.tail(id, 512 * 1024) {
        Ok(text) => text,
        Err(err) => return Output::error(format!("tipple jobs: {err}")),
    };
    let prefix = tail_job_lines(&raw, lines);
    if !prefix.is_empty() {
        let _ = writeln!(handle, "{prefix}");
        let _ = handle.flush();
    }
    let mut offset = std::fs::metadata(registry.log_path(id))
        .map(|meta| meta.len())
        .unwrap_or(0);
    loop {
        match registry.tail_after(id, offset, 64 * 1024) {
            Ok((chunk, new_offset)) => {
                if !chunk.is_empty() {
                    let _ = handle.write_all(chunk.as_bytes());
                    let _ = handle.flush();
                }
                offset = new_offset;
            }
            Err(err) => return Output::error(format!("tipple jobs: {err}")),
        }
        let record = match registry.get(id) {
            Ok(Some(record)) => record,
            Ok(None) => break,
            Err(err) => return Output::error(format!("tipple jobs: {err}")),
        };
        if !record.status.is_running() {
            if let Ok((rest, _)) = registry.tail_after(id, offset, 64 * 1024) {
                if !rest.is_empty() {
                    let _ = handle.write_all(rest.as_bytes());
                    let _ = handle.flush();
                }
            }
            let status = match record.exit_code {
                Some(code) => format!("{} (code {code})", record.status.label()),
                None => record.status.label().to_string(),
            };
            let _ = writeln!(handle, "\njob {} {}", record.id, status);
            let _ = handle.flush();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Output::ok(String::new())
}

fn job_status_text(record: &tipple_jobs::JobRecord) -> String {
    match record.exit_code {
        Some(code) => format!("{} (code {code})", record.status.label()),
        None => record.status.label().to_string(),
    }
}

fn job_record_json(record: &tipple_jobs::JobRecord) -> serde_json::Value {
    serde_json::json!({
        "id": record.id,
        "command": record.command,
        "cwd": record.cwd,
        "pid": record.pid,
        "status": record.status.label(),
        "exitCode": record.exit_code,
        "startedAtMs": record.started_at_ms,
        "endedAtMs": record.ended_at_ms,
        "elapsedMs": record.elapsed_ms(tipple_jobs::now_ms()),
        "logPath": record.log_path,
        "running": record.status.is_running(),
    })
}

fn jobs_wait(registry: &tipple_jobs::JobRegistry, id: &str, timeout: u64, json: bool) -> Output {
    match registry.wait(id, timeout.saturating_mul(1000)) {
        Ok(record) => {
            let finished = !record.status.is_running();
            let success =
                record.status == tipple_jobs::JobStatus::Exited && record.exit_code == Some(0);
            let stdout = if json {
                format!("{}\n", job_record_json(&record))
            } else if finished {
                format!("job {} {}\n", record.id, job_status_text(&record))
            } else {
                format!("job {} still running after {timeout}s\n", record.id)
            };
            let stderr = if finished || json {
                String::new()
            } else {
                format!(
                    "tipple jobs: job {} did not finish within {timeout}s\n",
                    record.id
                )
            };
            Output {
                stdout,
                stderr,
                code: if success { 0 } else { 1 },
            }
        }
        Err(tipple_jobs::JobError::NotFound(_)) => {
            Output::error(format!("tipple jobs: no background job with id {id}"))
        }
        Err(err) => Output::error(format!("tipple jobs: {err}")),
    }
}

fn jobs_logs(registry: &tipple_jobs::JobRegistry, id: &str, lines: usize) -> Output {
    match registry.get(id) {
        Ok(Some(_)) => {}
        Ok(None) => return Output::error(format!("tipple jobs: no background job with id {id}")),
        Err(err) => return Output::error(format!("tipple jobs: {err}")),
    }
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    let raw = registry.tail(id, 512 * 1024).unwrap_or_default();
    let prefix = tail_job_lines(&raw, lines);
    if !prefix.is_empty() {
        let _ = writeln!(handle, "{prefix}");
        let _ = handle.flush();
    }
    let path = registry.log_path(id);
    let mut follower = tipple_jobs::LogFollower::open(&path);
    follower.start_at_end();
    loop {
        match follower.poll(64 * 1024) {
            Ok((chunk, rotated)) => {
                if rotated {
                    let _ = writeln!(handle, "\n[log rotated]\n");
                    let _ = handle.flush();
                }
                if !chunk.is_empty() {
                    let _ = handle.write_all(chunk.as_bytes());
                    let _ = handle.flush();
                }
            }
            Err(err) => return Output::error(format!("tipple jobs: {err}")),
        }
        let record = match registry.get(id) {
            Ok(Some(record)) => record,
            Ok(None) => break,
            Err(err) => return Output::error(format!("tipple jobs: {err}")),
        };
        if !record.status.is_running() {
            if let Ok((chunk, _)) = follower.poll(64 * 1024) {
                if !chunk.is_empty() {
                    let _ = handle.write_all(chunk.as_bytes());
                    let _ = handle.flush();
                }
            }
            let _ = writeln!(handle, "\njob {} {}", record.id, job_status_text(&record));
            let _ = handle.flush();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Output::ok(String::new())
}

fn jobs_command(args: JobsArgs) -> Output {
    let registry = tipple_jobs::JobRegistry::from_env();
    match args.action.unwrap_or(JobsAction::List { json: false }) {
        JobsAction::List { json } => match registry.list() {
            Ok(records) => {
                if json {
                    let payload: Vec<serde_json::Value> =
                        records.iter().map(job_record_json).collect();
                    Output::ok(format!("{}\n", serde_json::Value::Array(payload)))
                } else {
                    Output::ok(format_jobs_list(&records))
                }
            }
            Err(err) => Output::error(format!("tipple jobs: {err}")),
        },
        JobsAction::Show { id, tail, json } => match registry.get(&id) {
            Ok(Some(record)) => {
                let raw = registry.tail(&id, 512 * 1024).unwrap_or_default();
                let shown = tail_job_lines(&raw, tail);
                if json {
                    let mut payload = job_record_json(&record);
                    if let Some(map) = payload.as_object_mut() {
                        map.insert("output".to_string(), serde_json::Value::String(shown));
                    }
                    Output::ok(format!("{payload}\n"))
                } else {
                    Output::ok(format_job_show(&record, &shown))
                }
            }
            Ok(None) => Output::error(format!("tipple jobs: no background job with id {id}")),
            Err(err) => Output::error(format!("tipple jobs: {err}")),
        },
        JobsAction::Attach { id, lines } => attach_job(&registry, &id, lines),
        JobsAction::Kill { id } => match registry.kill(&id) {
            Ok(record) => Output::ok(format!(
                "job {} {}",
                record.id,
                match record.exit_code {
                    Some(code) => format!("{} (code {code})", record.status.label()),
                    None => record.status.label().to_string(),
                }
            )),
            Err(tipple_jobs::JobError::NotFound(_)) => {
                Output::error(format!("tipple jobs: no background job with id {id}"))
            }
            Err(err) => Output::error(format!("tipple jobs: {err}")),
        },
        JobsAction::Wait { id, timeout, json } => jobs_wait(&registry, &id, timeout, json),
        JobsAction::Logs { id, lines } => jobs_logs(&registry, &id, lines),
        JobsAction::Watch {
            interval_ms,
            notify,
            once,
        } => jobs_watch(&registry, interval_ms, notify, once),
    }
}

#[derive(Default)]
struct JobWatchState {
    running: std::collections::BTreeSet<String>,
    reported: std::collections::BTreeSet<String>,
}

impl JobWatchState {
    fn observe(&mut self, records: &[tipple_jobs::JobRecord]) -> Vec<(String, bool)> {
        let mut finished = Vec::new();
        for record in records {
            if record.status.is_running() {
                self.running.insert(record.id.clone());
                continue;
            }
            if self.running.contains(&record.id) && self.reported.insert(record.id.clone()) {
                let status = match record.exit_code {
                    Some(code) => format!("{} (code {code})", record.status.label()),
                    None => record.status.label().to_string(),
                };
                let failed = record.exit_code.map(|code| code != 0).unwrap_or(false);
                finished.push((
                    format!("job {} {status} · {}", record.id, record.command),
                    failed,
                ));
            }
        }
        finished
    }
}

fn jobs_watch(
    registry: &tipple_jobs::JobRegistry,
    interval_ms: u64,
    notify: bool,
    once: bool,
) -> Output {
    let mut state = JobWatchState::default();
    let mut out = String::new();
    let mut code = 0;
    let mut announced = false;
    loop {
        let records = match registry.list() {
            Ok(records) => records,
            Err(err) => return Output::error(format!("tipple jobs: {err}")),
        };
        if once {
            for record in &records {
                state.running.insert(record.id.clone());
            }
        }
        for (line, failed) in state.observe(&records) {
            out.push_str(&line);
            out.push('\n');
            if failed {
                code = 1;
            }
            if notify {
                out.push_str(&crate::notify::push_notification("Tipple job", &line, true));
            }
        }
        let running: Vec<&tipple_jobs::JobRecord> = records
            .iter()
            .filter(|record| record.status.is_running())
            .collect();
        if running.is_empty() {
            if out.is_empty() && !once {
                out.push_str("no running background jobs\n");
            }
            break;
        }
        if once {
            break;
        }
        if !announced {
            let ids: Vec<String> = running.iter().map(|record| record.id.clone()).collect();
            out.push_str(&format!(
                "waiting for {} job(s): {}\n",
                ids.len(),
                ids.join(", ")
            ));
            announced = true;
        }
        std::thread::sleep(std::time::Duration::from_millis(interval_ms.max(50)));
    }
    Output {
        stdout: out,
        stderr: String::new(),
        code,
    }
}

fn map_command(args: MapArgs, cwd: Option<PathBuf>) -> Output {
    let base =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let target = match args.path {
        Some(path) => {
            if path.is_absolute() {
                path
            } else {
                base.join(path)
            }
        }
        None => base,
    };
    if !target.exists() {
        return Output::error(format!("tipple map: path not found: {}", target.display()));
    }
    let map = tipple_tools::build_repo_map(&target);
    if args.json {
        Output::ok(map.to_json())
    } else {
        Output::ok(map.format_text(args.limit, args.symbols))
    }
}

fn failure_log_command(args: FailureLogArgs, cwd: Option<PathBuf>) -> Output {
    let base = cwd
        .map(|dir| resolve_cli_cwd(&dir))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let log = match &args.file {
        Some(path) if path.to_string_lossy() != "-" => {
            let resolved = if path.is_absolute() {
                path.clone()
            } else {
                base.join(path)
            };
            match std::fs::read(&resolved) {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(err) => {
                    return Output::error(format!(
                        "tipple failure-log: cannot read {}: {err}",
                        resolved.display()
                    ))
                }
            }
        }
        _ => {
            let mut bytes = Vec::new();
            if let Err(err) = std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes) {
                return Output::error(format!("tipple failure-log: cannot read stdin: {err}"));
            }
            String::from_utf8_lossy(&bytes).into_owned()
        }
    };
    let options = tipple_tools::failure_log::FailureLogOptions {
        context: args.context,
        top: args.top,
    };
    let report = tipple_tools::failure_log::analyze_log(&log, &base, &options);
    if args.json {
        return match serde_json::to_string_pretty(&report) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple failure-log: {err}")),
        };
    }
    Output::ok(tipple_tools::failure_log::format_report(&report))
}

fn impact_command(args: ImpactArgs, cwd: Option<PathBuf>) -> Output {
    let base =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let files = if args.files.is_empty() {
        tipple_tools::changed_files_from_git(&base)
    } else {
        args.files
    };
    let report = tipple_tools::impacted_tests(&base, &files);
    if args.json {
        Output::ok(report.to_json())
    } else {
        Output::ok(report.format_text())
    }
}

fn hotspots_command(args: HotspotsArgs, cwd: Option<PathBuf>) -> Output {
    let base =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let subpath = args.path.map(|path| path.to_string_lossy().to_string());
    match tipple_tools::analyze_hotspots(&base, args.days, args.limit, subpath.as_deref()) {
        Ok(report) => {
            if args.json {
                Output::ok(report.to_json())
            } else {
                Output::ok(report.format_text())
            }
        }
        Err(message) => Output::error(format!("tipple hotspots: {message}")),
    }
}

fn pr_command(args: PrArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    match args.action {
        Some(PrAction::Review(review)) => pr_review_command(review, &directory, &config),
        Some(PrAction::Narrative(narrative)) => pr_narrative_command(narrative, &directory),
        Some(PrAction::Create(create)) => pr_create_command(create, &directory, &config),
        None => pr_create_command(args.create, &directory, &config),
    }
}

fn pr_narrative_command(args: PrNarrativeArgs, directory: &Path) -> Output {
    let options = tipple_tools::NarrativeOptions {
        base: args.base,
        title: args.title,
        issue: args.issue,
        verification: args.verification,
        ..tipple_tools::NarrativeOptions::default()
    };
    match tipple_tools::build_narrative(directory, &options) {
        Ok(narrative) => {
            let text = tipple_tools::format_narrative(&narrative);
            if let Some(path) = args.out {
                if let Err(err) = std::fs::write(&path, &text) {
                    return Output::error(format!("tipple pr narrative: {err}"));
                }
            }
            if args.json {
                match serde_json::to_string_pretty(&narrative) {
                    Ok(json) => Output::ok(format!("{json}\n")),
                    Err(err) => Output::error(format!("tipple pr narrative: {err}")),
                }
            } else {
                Output::ok(text)
            }
        }
        Err(err) => Output::error(format!("tipple pr narrative: {err}")),
    }
}

fn pr_create_command(create: PrCreateArgs, directory: &Path, config: &Config) -> Output {
    let auto = config.auto_pr.clone();
    let options = tipple_tools::AutoPrOptions {
        branch_prefix: auto.branch_prefix,
        branch: create.branch,
        base: create.base.or(auto.base),
        draft: create.draft || auto.draft,
        labels: if create.labels.is_empty() {
            auto.labels
        } else {
            create.labels
        },
        title: create.title,
        body: create.body,
        issue: create.issue,
        commit_message: create.message,
        verification: create.verification,
        create_branch: true,
    };
    match tipple_tools::create_auto_pr(directory, &options) {
        Ok(report) if create.json => match serde_json::to_string_pretty(&report) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple pr: {err}")),
        },
        Ok(report) => Output::ok(tipple_tools::format_report(&report)),
        Err(err) => Output::error(format!("tipple pr: {err}")),
    }
}

fn pr_review_command(args: PrReviewArgs, directory: &Path, config: &Config) -> Output {
    let review = &config.pr_review;
    let auto_apply = args.apply || (review.auto_apply && !args.dry_run);
    let options = tipple_tools::PrReviewOptions {
        repo: args.repo.clone(),
        max_comments: args.max_comments.unwrap_or(review.max_comments),
        auto_apply,
        ignore_users: review.ignore_users.clone(),
        ignore_resolved: review.ignore_resolved,
        request_review: review.request_review,
    };
    match tipple_tools::review_pr(directory, args.number, &options) {
        Ok(report) if args.json => match serde_json::to_string_pretty(&report) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple pr review: {err}")),
        },
        Ok(report) => Output::ok(tipple_tools::format_review_report(&report)),
        Err(err) => Output::error(format!("tipple pr review: {err}")),
    }
}

fn migrate_command(args: MigrateArgs, cwd: Option<PathBuf>) -> Output {
    let paths = tipple_config::paths();
    let base =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let root = if args.global {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| base.clone())
    } else {
        base
    };
    let (tipple_md, config_file) = if args.global {
        (paths.config_dir.join("TIPPLE.md"), paths.config_file)
    } else {
        (root.join("TIPPLE.md"), paths.config_file)
    };
    let options = tipple_config::import::ImportOptions {
        root,
        tipple_md,
        config_file,
        apply: args.apply,
        force: args.force,
        global: args.global,
    };
    match tipple_config::import::import_from(&options) {
        Ok(report) if args.json => match serde_json::to_string_pretty(&report) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple migrate: {err}")),
        },
        Ok(report) => Output::ok(tipple_config::import::format_import_report(&report)),
        Err(err) => Output::error(format!("tipple migrate: {err}")),
    }
}

fn conventions_command(args: ConventionsArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let discovered = tipple_tools::discover_conventions(&directory);
    let written = if args.apply {
        match tipple_tools::write_conventions(&directory, &discovered) {
            Ok(path) => Some(path),
            Err(err) => return Output::error(format!("tipple conventions: {err}")),
        }
    } else {
        None
    };
    if args.json {
        return match serde_json::to_string_pretty(&discovered) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple conventions: {err}")),
        };
    }
    Output::ok(tipple_tools::format_conventions_report(
        &discovered,
        written.as_deref(),
    ))
}

async fn issue_command(args: IssueArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let mut options = tipple_tools::IssueTrackerOptions::from_config(&config.issues);
    if let Some(provider) = &args.provider {
        options.provider = provider.clone();
    }
    if let Some(repo) = &args.repo {
        options.repo = Some(repo.clone());
    }
    match args.action {
        IssueAction::List { query, state } => {
            options.state = state;
            let query_text = query.join(" ");
            let query = if query_text.trim().is_empty() {
                None
            } else {
                Some(query_text)
            };
            match tipple_tools::list_issues(&directory, query.as_deref(), &options).await {
                Ok(issues) if args.json => match serde_json::to_string_pretty(&issues) {
                    Ok(json) => Output::ok(format!("{json}\n")),
                    Err(err) => Output::error(format!("tipple issue: {err}")),
                },
                Ok(issues) => Output::ok(tipple_tools::format_issue_list(&issues)),
                Err(err) => Output::error(format!("tipple issue: {err}")),
            }
        }
        IssueAction::Show { id } => {
            match tipple_tools::get_issue(&directory, &id, &options).await {
                Ok(detail) if args.json => match serde_json::to_string_pretty(&detail) {
                    Ok(json) => Output::ok(format!("{json}\n")),
                    Err(err) => Output::error(format!("tipple issue: {err}")),
                },
                Ok(detail) => Output::ok(tipple_tools::format_issue_detail(&detail)),
                Err(err) => Output::error(format!("tipple issue: {err}")),
            }
        }
        IssueAction::Create {
            title,
            body,
            labels,
        } => {
            let body = body.unwrap_or_default();
            match tipple_tools::create_issue(&directory, &title, &body, &labels, &options).await {
                Ok(issue) if args.json => match serde_json::to_string_pretty(&issue) {
                    Ok(json) => Output::ok(format!("{json}\n")),
                    Err(err) => Output::error(format!("tipple issue: {err}")),
                },
                Ok(issue) => Output::ok(format!(
                    "created issue {} {}\n",
                    issue
                        .number
                        .map(|number| format!("#{number}"))
                        .unwrap_or_else(|| issue.id.clone()),
                    issue.url.clone().unwrap_or_default()
                )),
                Err(err) => Output::error(format!("tipple issue: {err}")),
            }
        }
        IssueAction::Comment { id, text } => {
            let body = text.join(" ");
            match tipple_tools::comment_issue(&directory, &id, &body, &options).await {
                Ok(message) if args.json => {
                    Output::ok(format!("{}\n", serde_json::json!({"message": message})))
                }
                Ok(message) => Output::ok(format!("{message}\n")),
                Err(err) => Output::error(format!("tipple issue: {err}")),
            }
        }
        IssueAction::Close { id } => {
            match tipple_tools::close_issue(&directory, &id, &options).await {
                Ok(message) if args.json => {
                    Output::ok(format!("{}\n", serde_json::json!({"message": message})))
                }
                Ok(message) => Output::ok(format!("{message}\n")),
                Err(err) => Output::error(format!("tipple issue: {err}")),
            }
        }
        IssueAction::Label { id, labels } => {
            match tipple_tools::label_issue(&directory, &id, &labels, &options).await {
                Ok(message) if args.json => {
                    Output::ok(format!("{}\n", serde_json::json!({"message": message})))
                }
                Ok(message) => Output::ok(format!("{message}\n")),
                Err(err) => Output::error(format!("tipple issue: {err}")),
            }
        }
        IssueAction::Assign { id, assignee } => {
            match tipple_tools::assign_issue(&directory, &id, &assignee, &options).await {
                Ok(message) if args.json => {
                    Output::ok(format!("{}\n", serde_json::json!({"message": message})))
                }
                Ok(message) => Output::ok(format!("{message}\n")),
                Err(err) => Output::error(format!("tipple issue: {err}")),
            }
        }
        IssueAction::Triage {
            ids,
            apply,
            no_comment,
            limit,
        } => {
            let mut triage = config.issues.triage.clone();
            if no_comment {
                triage.comment = false;
            }
            match tipple_tools::triage_issues(&directory, &options, &triage, apply, &ids, limit)
                .await
            {
                Ok(report) if args.json => match serde_json::to_string_pretty(&report) {
                    Ok(json) => Output::ok(format!("{json}\n")),
                    Err(err) => Output::error(format!("tipple issue: {err}")),
                },
                Ok(report) => Output::ok(tipple_tools::format_triage_report(&report)),
                Err(err) => Output::error(format!("tipple issue: {err}")),
            }
        }
    }
}

async fn ship_command(args: ShipArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let issue_options = tipple_tools::IssueTrackerOptions::from_config(&config.issues);
    let mut pipeline = tipple_tools::IssuePrOptions::from_config(&config.issue_pr);
    if let Some(command) = &args.test_command {
        pipeline.test_command = Some(command.clone());
    }
    if args.draft {
        pipeline.draft = true;
    }
    if args.no_plan {
        pipeline.plan = false;
    }
    let issue_id = if args.pick {
        match tipple_tools::list_issues(&directory, None, &issue_options).await {
            Ok(issues) => match tipple_tools::choose_issue(&issues, args.label.as_deref()) {
                Some(issue) => match &issue.number {
                    Some(number) => number.to_string(),
                    None => issue.id.clone(),
                },
                None => {
                    return Output::error("tipple ship: no open issues to pick from".to_string())
                }
            },
            Err(err) => return Output::error(format!("tipple ship: {err}")),
        }
    } else {
        match args.issue.clone() {
            Some(id) => id,
            None => {
                return Output::usage("tipple ship: pass an issue number or --pick".to_string())
            }
        }
    };
    let detail = match tipple_tools::get_issue(&directory, &issue_id, &issue_options).await {
        Ok(detail) => detail,
        Err(err) => return Output::error(format!("tipple ship: {err}")),
    };
    let registry = tipple_provider::ProviderRegistry::from_config(&config);
    let available = registry.names();
    let provider_name = select_provider(&config, &available, args.provider.as_deref());
    let provider = match registry.resolve(&provider_name) {
        Ok(provider) => provider,
        Err(err) => return friendly_error_output(&err.to_string(), Some(&provider_name), false),
    };
    let model = args
        .model
        .clone()
        .unwrap_or_else(|| select_model(&config, &provider_name, None));
    let tools = tool_registry_in(&config, &directory);
    let max_turns = args.max_turns.unwrap_or(30);
    let loop_config = run::loop_config(&provider_name, &model, max_turns);
    let reference = tipple_tools::issue_reference(&detail.issue);
    let mut plan_text = String::new();
    if pipeline.plan {
        let mut plan_out: Vec<u8> = Vec::new();
        let mut plan_err: Vec<u8> = Vec::new();
        let plan_prompt = tipple_tools::build_plan_prompt(&detail);
        let code = run::stream_agent(
            provider.clone(),
            tools.clone(),
            loop_config.clone(),
            directory.clone(),
            plan_prompt,
            false,
            &mut plan_out,
            &mut plan_err,
        )
        .await;
        if code != 0 {
            return Output::error(format!(
                "tipple ship: planning {reference} failed\n{}",
                String::from_utf8_lossy(&plan_err).trim_end()
            ));
        }
        plan_text = String::from_utf8_lossy(&plan_out).into_owned();
    }
    let plan = tipple_tools::parse_plan(&detail, &plan_text);
    if args.plan_only {
        return Output::ok(format!("{}\n", plan_text.trim()));
    }
    let mut impl_out: Vec<u8> = Vec::new();
    let mut impl_err: Vec<u8> = Vec::new();
    let implementation_prompt = tipple_tools::build_implementation_prompt(&detail, &plan_text);
    let code = run::stream_agent(
        provider.clone(),
        tools.clone(),
        loop_config.clone(),
        directory.clone(),
        implementation_prompt,
        false,
        &mut impl_out,
        &mut impl_err,
    )
    .await;
    if code != 0 {
        return Output::error(format!(
            "tipple ship: implementing {reference} failed\n{}",
            String::from_utf8_lossy(&impl_err).trim_end()
        ));
    }
    let test = match pipeline.test_command.clone() {
        Some(command) if !command.trim().is_empty() => {
            let outcome = tipple_tools::run_test_command(&directory, &command);
            if !outcome.success {
                return Output::error(format!(
                    "tipple ship: tests failed for {reference}, no pull request opened\n{}",
                    tipple_tools::format_test_outcome(&outcome)
                ));
            }
            Some(outcome)
        }
        _ => None,
    };
    let mut report = String::new();
    report.push_str(&format!("{reference}: {}\n", detail.issue.title));
    if !plan.steps.is_empty() {
        report.push_str(&format!("plan: {}\n", plan.steps.join("; ")));
    }
    if let Some(outcome) = &test {
        report.push_str(&format!(
            "tests: {} (exit {})\n",
            if outcome.success { "passed" } else { "failed" },
            outcome.code.unwrap_or(-1)
        ));
    }
    if args.no_pr {
        report.push_str("no pull request opened (--no-pr)\n");
        return Output::ok(report);
    }
    let title = tipple_tools::build_pr_title(&detail.issue);
    let body = tipple_tools::build_pr_body(&detail, &plan, test.as_ref());
    let pr_options = tipple_tools::AutoPrOptions {
        branch_prefix: pipeline.branch_prefix.clone(),
        draft: pipeline.draft,
        labels: pipeline.labels.clone(),
        title: Some(title.clone()),
        body: Some(body),
        issue: detail.issue.number.map(|number| number.to_string()),
        commit_message: Some(title),
        ..tipple_tools::AutoPrOptions::default()
    };
    match tipple_tools::create_auto_pr(&directory, &pr_options) {
        Ok(outcome) => {
            report.push_str(&tipple_tools::format_report(&outcome));
            if args.json {
                match serde_json::to_string_pretty(&outcome) {
                    Ok(json) => Output::ok(format!("{json}\n")),
                    Err(err) => Output::error(format!("tipple ship: {err}")),
                }
            } else {
                Output::ok(report)
            }
        }
        Err(err) => Output::error(format!("tipple ship: {err}")),
    }
}

fn commit_command(args: CommitArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let mut options = tipple_tools::CommitOptions::from_config(&config.commit);
    if args.all {
        options.stage_all = true;
    }
    if args.allow_secrets {
        options.allow_secrets = true;
    }
    if args.sign {
        options.sign = true;
    }
    if args.scan_only {
        return match tipple_tools::scan_staged_or_all(&directory, args.all) {
            Ok(report) if args.json => match serde_json::to_string_pretty(&report) {
                Ok(json) => Output::ok(format!("{json}\n")),
                Err(err) => Output::error(format!("tipple commit: {err}")),
            },
            Ok(report) => Output::ok(tipple_tools::format_secret_scan(&report)),
            Err(err) => Output::error(format!("tipple commit: {err}")),
        };
    }
    match tipple_tools::commit_changes(&directory, args.message.as_deref(), &options) {
        Ok(outcome) if args.json => match serde_json::to_string_pretty(&outcome) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple commit: {err}")),
        },
        Ok(outcome) if outcome.blocked => {
            Output::error(tipple_tools::format_commit_outcome(&outcome))
        }
        Ok(outcome) => Output::ok(tipple_tools::format_commit_outcome(&outcome)),
        Err(err) => Output::error(format!("tipple commit: {err}")),
    }
}

fn signing_command(args: SigningArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    match args.action.unwrap_or(SigningAction::Status { json: false }) {
        SigningAction::Status { json } => match tipple_tools::signing_status(&directory) {
            Ok(status) if json => match serde_json::to_string_pretty(&status) {
                Ok(json) => Output::ok(format!("{json}\n")),
                Err(err) => Output::error(format!("tipple signing: {err}")),
            },
            Ok(status) => Output::ok(tipple_tools::format_signing_status(&status)),
            Err(err) => Output::error(format!("tipple signing: {err}")),
        },
        SigningAction::Setup {
            format,
            key,
            email,
            json,
        } => {
            let result = match format.to_ascii_lowercase().as_str() {
                "ssh" => {
                    tipple_tools::setup_ssh_signing(&directory, key.as_deref(), email.as_deref())
                }
                "gpg" | "openpgp" => {
                    let key = key
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty());
                    match key {
                        Some(key) => tipple_tools::setup_gpg_signing(&directory, key),
                        None => Err("--key <gpg-key-id> is required for gpg signing".to_string()),
                    }
                }
                other => Err(format!("unknown signing format `{other}` (use ssh or gpg)")),
            };
            match result {
                Ok(status) if json => match serde_json::to_string_pretty(&status) {
                    Ok(json) => Output::ok(format!("{json}\n")),
                    Err(err) => Output::error(format!("tipple signing: {err}")),
                },
                Ok(status) => Output::ok(tipple_tools::format_signing_status(&status)),
                Err(err) => Output::error(format!("tipple signing: {err}")),
            }
        }
    }
}

fn protect_command(args: ProtectArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    match tipple_tools::branch_protection(&directory, args.branch.as_deref(), args.repo.as_deref())
    {
        Ok(status) if args.json => match serde_json::to_string_pretty(&status) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple protect: {err}")),
        },
        Ok(status) => Output::ok(tipple_tools::format_protection(&status)),
        Err(err) => Output::error(format!("tipple protect: {err}")),
    }
}

fn changelog_command(args: ChangelogArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let mut options = tipple_tools::ChangelogOptions::from_config(&config.changelog);
    options.from = args.from.clone().or(options.from);
    options.to = args.to.clone().or(options.to);
    options.version = args.version.clone().or(options.version);
    options.date = args.date.clone().or(options.date);
    options.repo_url = args.repo_url.clone().or(options.repo_url);
    options.include_merges = args.include_merges;
    let unreleased = options
        .version
        .as_deref()
        .map(str::trim)
        .map(|value| value.is_empty() || value.eq_ignore_ascii_case("unreleased"))
        .unwrap_or(true);
    if args.date.is_some() && unreleased {
        return Output::error(
            "tipple changelog: --date needs --version (the Unreleased heading has no date)"
                .to_string(),
        );
    }
    let write_path = match &args.output {
        Some(path) => Some(path.clone()),
        None if args.write => Some(directory.join(&options.file)),
        None => None,
    };
    let written = match write_path {
        Some(path) => {
            options.file = path.to_string_lossy().into_owned();
            match tipple_tools::write_changelog(&directory, &options) {
                Ok(written) => Some(written),
                Err(err) => return Output::error(format!("tipple changelog: {err}")),
            }
        }
        None => None,
    };
    let section = match &written {
        Some((section, _)) => section.clone(),
        None => match tipple_tools::build_changelog(&directory, &options) {
            Ok(section) => section,
            Err(err) => return Output::error(format!("tipple changelog: {err}")),
        },
    };
    if args.json {
        return match serde_json::to_string_pretty(&section) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple changelog: {err}")),
        };
    }
    match written {
        Some((_, path)) => Output::ok(format!(
            "{}\nwrote {} ({} commits from {})",
            section.markdown.trim_end(),
            path.display(),
            section.commits.len(),
            section.range
        )),
        None => Output::ok(section.markdown),
    }
}

fn semver_command(args: SemverArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let options = tipple_tools::SemverOptions {
        base: args.base.clone(),
        head: args.head.clone(),
    };
    match tipple_tools::compare_refs(&directory, &options) {
        Ok(report) if args.json => match serde_json::to_string_pretty(&report) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple semver: {err}")),
        },
        Ok(report) => Output::ok(report.summary),
        Err(err) => Output::error(format!("tipple semver: {err}")),
    }
}

fn release_command(args: ReleaseArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let mut options = tipple_tools::ReleaseOptions::from_config(&config.release);
    if let Some(bump) = args.bump.as_deref() {
        match tipple_tools::VersionBump::parse(bump) {
            Some(value) => options.bump = Some(value),
            None => {
                return Output::error(format!(
                    "tipple release: unknown bump `{bump}` (use patch, minor, or major)"
                ))
            }
        }
    }
    if args.version.is_some() {
        options.version = args.version.clone();
    }
    if args.date.is_some() {
        options.date = args.date.clone();
    }
    if args.from.is_some() {
        options.from = args.from.clone();
    }
    if args.repo_url.is_some() {
        options.repo_url = args.repo_url.clone();
    }
    if let Some(path) = &args.notes_file {
        options.notes_file = Some(path.to_string_lossy().into_owned());
    }
    if args.no_commit {
        options.commit = false;
    }
    if args.no_tag {
        options.tag = false;
    }
    if args.no_changelog {
        options.write_changelog = false;
    }
    options.allow_dirty = args.allow_dirty;
    if args.apply {
        return match tipple_tools::apply_release(&directory, &options) {
            Ok(outcome) if args.json => match serde_json::to_string_pretty(&outcome) {
                Ok(json) => Output::ok(format!("{json}\n")),
                Err(err) => Output::error(format!("tipple release: {err}")),
            },
            Ok(outcome) => Output::ok(format_release_outcome(&outcome)),
            Err(err) => Output::error(format!("tipple release: {err}")),
        };
    }
    match tipple_tools::plan_release(&directory, &options) {
        Ok(plan) if args.json => match serde_json::to_string_pretty(&plan) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple release: {err}")),
        },
        Ok(plan) => Output::ok(format_release_plan(&plan)),
        Err(err) => Output::error(format!("tipple release: {err}")),
    }
}

fn format_release_plan(plan: &tipple_tools::ReleasePlan) -> String {
    format!(
        "release {} -> {} (tag {}, {} commits from {})\n\n{}\n\nnotes:\n{}\n\nfiles: {}\ndry run: pass --apply to bump the version, update the changelog, commit, and tag\n",
        plan.current_version,
        plan.next_version,
        plan.tag,
        plan.commits.len(),
        plan.range,
        plan.changelog.trim_end(),
        plan.notes.trim_end(),
        plan.files.join(", ")
    )
}

fn format_release_outcome(outcome: &tipple_tools::ReleaseOutcome) -> String {
    let plan = &outcome.plan;
    let mut out = format!(
        "released {} (tag {}), {} commits from {}\n",
        plan.next_version,
        plan.tag,
        plan.commits.len(),
        plan.range
    );
    if let Some(commit) = &outcome.commit {
        out.push_str(&format!("commit {}\n", &commit[..commit.len().min(10)]));
    }
    if outcome.tag_created {
        out.push_str(&format!("tag {}\n", plan.tag));
    }
    if let Some(path) = &outcome.notes_path {
        out.push_str(&format!("notes {}\n", path));
    }
    out.push_str(&format!("files {}\n", outcome.files_written.join(", ")));
    out
}

fn ci_command(args: CiArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    match args.action {
        CiAction::Watch(watch) => ci_watch_command(watch, &directory, &config),
    }
}

fn ci_watch_command(args: CiWatchArgs, directory: &Path, config: &Config) -> Output {
    let watch = &config.ci_watch;
    let mut options = tipple_tools::CiWatchOptions::from_config(watch);
    options.repo = args.repo.clone();
    options.once = args.once;
    options.fix = !args.no_fix;
    if let Some(interval) = args.interval {
        options.poll_interval_secs = interval;
    }
    if let Some(max_attempts) = args.max_attempts {
        options.max_attempts = max_attempts;
    }
    let mut progress = Vec::new();
    let result =
        tipple_tools::watch_loop(
            directory,
            args.number,
            &options,
            &mut |name, value| match name {
                "ci/status" => {
                    let state = value
                        .get("state")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown");
                    progress.push(format!("ci: PR #{} checks {state}", args.number));
                }
                "ci/failure" => {
                    let failing = value
                        .get("failing")
                        .and_then(serde_json::Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(serde_json::Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default();
                    progress.push(format!("ci: failing checks: {failing}"));
                }
                "ci/fix" => {
                    let attempt = value
                        .get("attempt")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0);
                    let message = value
                        .get("message")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    progress.push(format!("ci: fix attempt {attempt}: {message}"));
                }
                _ => {}
            },
        );
    let mut stdout = String::new();
    for line in &progress {
        stdout.push_str(line);
        stdout.push('\n');
    }
    match result {
        Ok(report) if args.json => match serde_json::to_string_pretty(&report) {
            Ok(json) => Output::ok(format!("{stdout}{json}\n")),
            Err(err) => Output::error(format!("tipple ci watch: {err}")),
        },
        Ok(report) => {
            stdout.push_str(&tipple_tools::format_ci_report(&report));
            let code = match report.state.as_str() {
                "success" => 0,
                "pending" => 0,
                _ => 1,
            };
            Output {
                stdout,
                stderr: String::new(),
                code,
            }
        }
        Err(err) => Output::error(format!("tipple ci watch: {err}")),
    }
}

fn git_command(args: GitArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    match std::process::Command::new("git")
        .args(&args.args)
        .current_dir(&directory)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
    {
        Ok(output) => Output {
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            code: output.status.code().unwrap_or(1),
        },
        Err(err) => Output::error(format!("git failed to start: {err}")),
    }
}

fn format_second_opinion_output(report: &tipple_loop::SecondOpinionReport) -> String {
    let mut text = format!(
        "second opinion ({}/{}): {}\n",
        report.provider, report.model, report.summary
    );
    for finding in &report.findings {
        let location = match (&finding.file, finding.line) {
            (Some(file), Some(line)) => format!("{file}:{line}"),
            (Some(file), None) => file.clone(),
            _ => "change".to_string(),
        };
        text.push_str(&format!(
            "  [{}] {} — {}\n",
            finding.severity, location, finding.reason
        ));
    }
    for warning in &report.warnings {
        text.push_str(&format!("  warning: {warning}\n"));
    }
    if report.blocking {
        text.push_str("blocking findings require resolution or an explicit override\n");
    }
    text
}

async fn review_command(args: ReviewArgs) -> Output {
    if args.bots {
        return review_bots_command(args).await;
    }
    if !args.diff {
        return Output::usage("tipple: review supports --diff or --bots".to_string());
    }
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let diff = tipple_loop::collect_workspace_diff(&cwd);
    if diff.trim().is_empty() {
        return Output::ok("review: no working-tree changes\n".to_string());
    }
    let registry = tipple_provider::ProviderRegistry::from_config(&config);
    let names = registry.names();
    let writer_provider = select_provider(&config, &names, None);
    let writer_model = select_model(&config, &writer_provider, None);
    let mut providers = std::collections::BTreeMap::new();
    for name in &names {
        if let Ok(provider) = registry.resolve(name) {
            providers.insert(name.to_ascii_lowercase(), provider);
        }
    }
    let mut second = config.second_opinion.clone();
    second.enabled = true;
    second.trigger = "always".to_string();
    let provider_names: std::collections::BTreeSet<String> = providers.keys().cloned().collect();
    let routes = tipple_loop::reviewer_routes(
        &second,
        &config.roles,
        &config.general.fallback_models,
        &writer_provider,
        &writer_model,
        &provider_names,
    );
    let checklist = tipple_config::review_checklist::load_review_checklist(&cwd)
        .map(|checklist| tipple_config::review_checklist::prompt_section(&checklist))
        .filter(|section| !section.is_empty());
    let outcome = tipple_loop::run_second_opinion_with_checklist(
        &second,
        "manual review --diff",
        "working-tree changes",
        &diff,
        checklist.as_deref(),
        &routes,
        &providers,
    )
    .await;
    match outcome {
        tipple_loop::SecondOpinionOutcome::Skipped => {
            Output::ok("review: skipped (no reviewable diff)\n".to_string())
        }
        tipple_loop::SecondOpinionOutcome::Unavailable { warnings } => {
            let mut text = String::new();
            for warning in warnings {
                text.push_str(&format!("warning: {warning}\n"));
            }
            Output {
                stdout: text,
                stderr: String::new(),
                code: 0,
            }
        }
        tipple_loop::SecondOpinionOutcome::Completed(report) => {
            let mut text = format_second_opinion_output(&report);
            if report.blocking {
                if let Some(reason) = args
                    .override_reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                {
                    match tipple_loop::log_override(&report, reason) {
                        Ok(path) => text.push_str(&format!(
                            "override logged to {}: {reason}\n",
                            path.display()
                        )),
                        Err(err) => {
                            return Output::error(format!("tipple: cannot log override: {err}"))
                        }
                    }
                    Output::ok(text)
                } else {
                    Output {
                        stdout: text,
                        stderr: "tipple: blocking second-opinion findings; resolve them or pass --override-reason <reason>\n".to_string(),
                        code: 1,
                    }
                }
            } else {
                Output::ok(text)
            }
        }
    }
}

async fn review_bots_command(args: ReviewArgs) -> Output {
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let diff = tipple_loop::collect_workspace_diff(&cwd);
    if diff.trim().is_empty() {
        return Output::ok("review: no working-tree changes\n".to_string());
    }
    let bots = config.review_bots.selected(&args.bot);
    if bots.is_empty() {
        return Output::error(format!(
            "tipple: no review bot matches {}",
            args.bot.join(", ")
        ));
    }
    let registry = tipple_provider::ProviderRegistry::from_config(&config);
    let names = registry.names();
    let default_provider = select_provider(&config, &names, None);
    let default_model = select_model(&config, &default_provider, None);
    let mut providers = std::collections::BTreeMap::new();
    for name in &names {
        if let Ok(provider) = registry.resolve(name) {
            providers.insert(name.to_ascii_lowercase(), provider);
        }
    }
    let report = tipple_loop::run_review_bots(
        &bots,
        &diff,
        &providers,
        &default_provider,
        &default_model,
        config.review_bots.timeout_secs,
        &config.review_bots.blocking_severities,
    )
    .await;
    let mut text = if args.json {
        format!(
            "{}\n",
            serde_json::to_string_pretty(&tipple_loop::review_bots_value(&report))
                .unwrap_or_else(|_| "{}".to_string())
        )
    } else {
        tipple_loop::format_review_bots_report(&report)
    };
    if let Some(pr) = args.pr {
        match post_review_bot_comments(&cwd, pr, &report.findings) {
            Ok(posted) => text.push_str(&format!(
                "posted {posted} inline comment(s) on pull request #{pr}\n"
            )),
            Err(err) => {
                text.push_str(&format!("warning: {err}\n"));
                return Output {
                    stdout: text,
                    stderr: String::new(),
                    code: 1,
                };
            }
        }
    }
    Output::ok(text)
}

fn post_review_bot_comments(
    cwd: &Path,
    pr: u64,
    findings: &[tipple_loop::MergedFinding],
) -> Result<usize, String> {
    let inline: Vec<&tipple_loop::MergedFinding> = findings
        .iter()
        .filter(|finding| finding.file.is_some() && finding.line.is_some())
        .collect();
    if inline.is_empty() {
        return Ok(0);
    }
    let repo = tipple_tools::pr_review::repo_from_remote(cwd)
        .ok_or_else(|| "cannot determine repository from git remote".to_string())?;
    let pr_number = pr.to_string();
    let head = gh_stdout(&[
        "pr",
        "view",
        &pr_number,
        "--repo",
        &repo,
        "--json",
        "headRefOid",
        "--jq",
        ".headRefOid",
    ])?;
    let endpoint = format!("repos/{repo}/pulls/{pr}/comments");
    let mut posted = 0usize;
    for finding in inline {
        let file = finding.file.clone().unwrap_or_default();
        let line = finding.line.unwrap_or(1).to_string();
        let body = format!(
            "**{}** ({})\n\n{}",
            finding.severity,
            finding.bots.join(", "),
            finding.reason
        );
        let body_arg = format!("body={body}");
        let commit_arg = format!("commit_id={head}");
        let path_arg = format!("path={file}");
        let line_arg = format!("line={line}");
        let output = std::process::Command::new("gh")
            .args([
                "api",
                &endpoint,
                "-f",
                &body_arg,
                "-f",
                &commit_arg,
                "-f",
                &path_arg,
                "-F",
                &line_arg,
                "-f",
                "side=RIGHT",
            ])
            .output()
            .map_err(|err| format!("cannot run gh: {err}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!("gh api failed: {stderr}"));
        }
        posted += 1;
    }
    Ok(posted)
}

fn gh_stdout(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("gh")
        .args(args)
        .output()
        .map_err(|err| format!("cannot run gh: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("gh {} failed: {stderr}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

async fn run_command(args: RunArgs, agent: Option<String>, demo: bool) -> Output {
    let mut config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    for model in &args.fallback_models {
        let model = model.trim();
        if !model.is_empty()
            && !config
                .general
                .fallback_models
                .iter()
                .any(|existing| existing == model)
        {
            config.general.fallback_models.push(model.to_string());
        }
    }
    let cwd = args
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let mut resumed_state = match &args.resume {
        Some(id) => match tipple_session::SessionStore::default_store().resume(id) {
            Ok(state) => Some(state),
            Err(err) => return Output::error(format!("tipple: cannot resume {id}: {err}")),
        },
        None => None,
    };
    if let Some(count) = args.rewind {
        let Some(id) = args.resume.as_deref() else {
            return Output::usage("tipple: --rewind requires --resume <id>".to_string());
        };
        if count == 0 {
            return Output::usage("tipple: --rewind expects a count of at least 1".to_string());
        }
        let user_messages = resumed_state
            .as_ref()
            .map(|state| {
                state
                    .messages
                    .iter()
                    .filter(|message| message.role == tipple_provider::Role::User)
                    .count()
            })
            .unwrap_or(0);
        if count > user_messages {
            return Output::error(format!(
                "tipple: cannot rewind {count} user turn(s): session has {user_messages}"
            ));
        }
        let keep = count - 1;
        let store = tipple_session::SessionStore::default_store();
        let truncate = match store.open(id) {
            Ok(session) => session.truncate_user_messages(keep),
            Err(err) => return Output::error(format!("tipple: cannot rewind {id}: {err}")),
        };
        if let Err(err) = truncate {
            return Output::error(format!("tipple: cannot rewind {id}: {err}"));
        }
        match store.resume(id) {
            Ok(state) => resumed_state = Some(state),
            Err(err) => return Output::error(format!("tipple: cannot reload {id}: {err}")),
        }
    }
    let mut prompt = args.prompt.join(" ");
    let mut command_agent = None;
    let mut command_model = None;
    if prompt.trim_start().starts_with('/') {
        let report = tipple_config::CommandLoader::from_env(&cwd).load();
        for warning in &report.warnings {
            let _ = writeln!(io::stderr(), "warning: {warning}");
        }
        let resolver = tipple_config::CommandResolver::from_templates(report.commands);
        match resolver.resolve(&prompt) {
            Ok(Some(invocation)) => {
                prompt = invocation.prompt;
                command_agent = invocation.agent;
                command_model = invocation.model;
            }
            Ok(None) => {}
            Err(err) => return Output::error(format!("tipple: {err}")),
        }
    }
    let interrupted = resumed_state
        .as_ref()
        .and_then(|state| tipple_session::detect_interrupted(&state.messages));
    let recovering = prompt.trim().is_empty() && args.images.is_empty() && interrupted.is_some();
    if prompt.trim().is_empty() && args.images.is_empty() && !recovering {
        return Output::usage("tipple: run requires a prompt".to_string());
    }
    let restored_agent = args
        .subagent
        .clone()
        .or_else(|| agent.clone())
        .or(command_agent)
        .or_else(|| {
            resumed_state
                .as_ref()
                .and_then(|state| state.agent_mode.clone())
        });
    let selection = match resolve_agent(&cwd, restored_agent.as_deref()) {
        Ok(selection) => selection,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    let selection = with_read_only(selection, args.read_only);
    let (provider_name, provider, model) = if demo {
        (
            tipple_tui::demo::DEMO_PROVIDER.to_string(),
            std::sync::Arc::new(tipple_tui::demo::DemoProvider)
                as std::sync::Arc<dyn tipple_provider::Provider>,
            tipple_tui::demo::DEMO_MODEL.to_string(),
        )
    } else {
        let registry = tipple_provider::ProviderRegistry::from_config(&config);
        let available = registry.names();
        let provider_name = select_provider(
            &config,
            &available,
            args.provider.as_deref().or(selection.provider.as_deref()),
        );
        let provider = match registry.resolve(&provider_name) {
            Ok(provider) => provider,
            Err(err) => {
                return friendly_error_output(&err.to_string(), Some(&provider_name), args.verbose)
            }
        };
        let model = select_model(
            &config,
            &provider_name,
            args.model
                .as_deref()
                .or(command_model.as_deref())
                .or(selection.model.as_deref()),
        );
        (provider_name, provider, model)
    };
    let max_turns = args.max_turns.unwrap_or(tipple_loop::DEFAULT_MAX_TURNS);
    let mut history = resumed_state
        .as_ref()
        .map(|state| state.messages.clone())
        .unwrap_or_default();
    tipple_session::repair_interrupted(&mut history);
    let tools = apply_agent_tools(tool_registry_in(&config, &cwd), &selection);
    let loop_config = apply_agent_instructions(
        loop_config(&provider_name, &model, max_turns)
            .with_model_roles(&config.roles)
            .with_second_opinion_config(&config.second_opinion)
            .with_audit(&config.audit)
            .with_teams(&config.teams)
            .with_fallback_models(config.general.fallback_models.clone()),
        &tools,
        &selection,
    );
    let loop_config = match args.team.as_deref() {
        Some(team) => {
            let available = config.teams.keys().cloned().collect::<Vec<_>>().join(", ");
            match config
                .teams
                .keys()
                .find(|name| name.eq_ignore_ascii_case(team.trim()))
            {
                Some(name) => loop_config.with_active_team(name.clone()),
                None => {
                    return Output::error(format!(
                        "tipple: unknown team: {team} (available: {})",
                        if available.is_empty() {
                            "none".to_string()
                        } else {
                            available
                        }
                    ))
                }
            }
        }
        None => loop_config,
    };
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    let mut images = Vec::new();
    for path in &args.images {
        match tipple_provider::ImageContent::from_path(path, tipple_provider::MAX_IMAGE_BYTES) {
            Ok(image) => images.push(image),
            Err(err) => {
                return Output::error(format!("tipple: image {}: {err}", path.display()));
            }
        }
    }
    if !images.is_empty() && !tipple_provider::supports_images(&provider_name, &model) {
        let _ = writeln!(
            stderr,
            "warning: {model} does not accept images; dropping {} attachment(s)",
            images.len()
        );
        prompt.push_str(&format!(
            "\n[{} image attachment(s) omitted: model is text-only]",
            images.len()
        ));
        images.clear();
    }
    let session = match tipple_session::SessionStore::default_store()
        .create(cwd.display().to_string(), model.clone())
    {
        Ok(session) => {
            if let Some(state) = &resumed_state {
                if !state.todos.is_empty() {
                    let _ = session.set_todos(&state.todos);
                }
            }
            let _ = session.set_agent_mode(&selection.name);
            Some(std::sync::Arc::new(session))
        }
        Err(_) => None,
    };
    let auto_pr_config = config.auto_pr.clone();
    let code = if args.long {
        let mut long_config = config.long_session.clone();
        long_config.enabled = true;
        if let Some(value) = &args.start_at {
            long_config.start_at = value.clone();
        }
        if let Some(value) = args.min_duration {
            long_config.min_duration_secs = value;
        }
        if let Some(value) = args.max_duration {
            long_config.max_duration_secs = value;
        }
        if let Some(value) = args.tick_secs {
            long_config.tick_secs = value;
        }
        if let Some(value) = args.check_in_secs {
            long_config.check_in_every_secs = value;
        }
        if let Some(value) = args.turn_budget {
            long_config.turn_budget_usd = Some(value);
        }
        if let Some(value) = args.total_budget {
            long_config.total_budget_usd = Some(value);
        }
        let session_id = session
            .as_ref()
            .map(|session| session.id().to_string())
            .unwrap_or_else(|| format!("long-{}", tipple_loop::now_ms()));
        let options = tipple_loop::LongSessionOptions {
            session_id: session_id.clone(),
            goal: args.goal.clone().unwrap_or_default(),
            prompt: prompt.clone(),
            config: long_config,
            state_dir: None,
            session: session.clone(),
        };
        run::stream_long_session(
            provider,
            tools,
            loop_config,
            cwd.clone(),
            history,
            options,
            args.json,
            Some(config),
            tipple_loop::Cancellation::new(),
            &mut stdout,
            &mut stderr,
        )
        .await
    } else if recovering {
        if let Some(id) = args.resume.as_deref() {
            let detail = interrupted
                .as_ref()
                .map(|item| item.description())
                .unwrap_or_default();
            let _ = writeln!(
                stderr,
                "resuming interrupted turn in session {id}: {detail}"
            );
        }
        run::stream_agent_resume_cancel(
            provider,
            tools,
            loop_config,
            cwd.clone(),
            history,
            args.json,
            args.verbose,
            session,
            Some(config),
            args.override_second_opinion.clone(),
            tipple_loop::Cancellation::new(),
            &mut stdout,
            &mut stderr,
        )
        .await
    } else {
        stream_agent_with_history_images(
            provider,
            tools,
            loop_config,
            cwd.clone(),
            history,
            prompt.clone(),
            images,
            args.json,
            args.verbose,
            session,
            args.override_second_opinion.clone(),
            &mut stdout,
            &mut stderr,
        )
        .await
    };
    if code == 0 && (args.pr || (auto_pr_config.enabled && auto_pr_config.run_on_finish)) {
        let title: String = prompt
            .lines()
            .next()
            .unwrap_or("Update workspace")
            .trim()
            .chars()
            .take(72)
            .collect();
        let options = tipple_tools::AutoPrOptions {
            branch_prefix: auto_pr_config.branch_prefix,
            base: auto_pr_config.base,
            draft: auto_pr_config.draft,
            labels: auto_pr_config.labels,
            title: Some(title),
            verification: Vec::new(),
            ..tipple_tools::AutoPrOptions::default()
        };
        match tipple_tools::create_auto_pr(&cwd, &options) {
            Ok(report) => {
                let _ = writeln!(stdout, "{}", tipple_tools::format_report(&report));
            }
            Err(err) => {
                let _ = writeln!(stderr, "auto-pr: {err}");
            }
        }
    }
    Output {
        stdout: String::new(),
        stderr: String::new(),
        code,
    }
}

fn models_command(args: ModelsArgs) -> Output {
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let provider_names = tipple_provider::ProviderRegistry::from_config(&config).names();
    let default_provider = select_provider(&config, &provider_names, None);
    let default_model = select_model(&config, &default_provider, None);
    if args.routes
        || args
            .provider
            .as_deref()
            .map(|value| value.eq_ignore_ascii_case("routes"))
            .unwrap_or(false)
    {
        return Output::ok(format_model_routes(
            &config,
            &default_provider,
            &default_model,
            &provider_names,
        ));
    }
    if args.roles
        || args
            .provider
            .as_deref()
            .map(|value| value.eq_ignore_ascii_case("roles"))
            .unwrap_or(false)
    {
        return Output::ok(format_model_roles(
            &config,
            &default_provider,
            &default_model,
            &provider_names,
        ));
    }
    let filter = args.provider.as_deref();
    if let Some(filter) = filter {
        if !known_providers()
            .iter()
            .any(|name| name.eq_ignore_ascii_case(filter))
        {
            return Output::usage(format!("tipple: unknown provider: {filter}"));
        }
    }
    let catalogs = static_catalog();
    let mut text = format_models(
        &catalogs,
        Some(&default_provider),
        Some(&default_model),
        filter,
    );
    if provider_names.is_empty() && filter.is_none() {
        text.push_str(
            "\nno providers configured — add a key with `tipple auth set <provider> <key>` (see `tipple auth status`)\n",
        );
    }
    Output::ok(text)
}

fn auth_status_command() -> Output {
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let store = tipple_config::default_store();
    let rows = auth_status_rows(&config, &|key| std::env::var(key).ok(), store.as_ref());
    Output::ok(format_auth_status(&rows))
}

fn prompt_api_key(provider: &str, key: Option<String>) -> Result<String, Output> {
    let key = match key {
        Some(key) => key,
        None => {
            if !io::stdin().is_terminal() {
                return Err(Output::error(format!(
                    "tipple: pass the key for {provider} as an argument (stdin is not a terminal)"
                )));
            }
            eprint!("API key for {provider}: ");
            let _ = io::stderr().flush();
            let mut line = String::new();
            if io::stdin().read_line(&mut line).is_err() {
                return Err(Output::error("tipple: failed to read API key".to_string()));
            }
            line.trim().to_string()
        }
    };
    if key.trim().is_empty() {
        return Err(Output::error(
            "tipple: API key must not be empty".to_string(),
        ));
    }
    Ok(key.trim().to_string())
}

fn clear_plaintext_key(provider: &str) -> Result<bool, Output> {
    let paths = tipple_config::paths();
    let mut config = match tipple_config::load_from(&paths.config_file) {
        Ok(config) => config,
        Err(err) => return Err(Output::error(format!("tipple: {err}"))),
    };
    let key = if config.providers.contains_key(provider) {
        provider.to_string()
    } else {
        provider.to_ascii_lowercase()
    };
    let removed = match config.providers.get_mut(&key) {
        Some(entry) => entry.api_key.take().is_some(),
        None => false,
    };
    if removed {
        if let Err(err) = tipple_config::save_to(&config, &paths.config_file) {
            return Err(Output::error(format!("tipple: {err}")));
        }
    }
    Ok(removed)
}

fn auth_set_command(provider: &str, key: Option<String>) -> Output {
    let provider = provider.trim().to_ascii_lowercase();
    let key = match prompt_api_key(&provider, key) {
        Ok(key) => key,
        Err(output) => return output,
    };
    let store = tipple_config::default_store();
    let description = store.describe();
    if let Err(err) = tipple_config::store_api_key(&provider, &key) {
        return Output::error(format!("tipple: failed to store API key: {err}"));
    }
    if let Err(output) = clear_plaintext_key(&provider) {
        return output;
    }
    Output::ok(format!("saved API key for {provider} in {description}\n"))
}

fn auth_remove_command(provider: &str) -> Output {
    let provider = provider.trim().to_ascii_lowercase();
    let store = tipple_config::default_store();
    let description = store.describe();
    let removed_stored = match tipple_config::delete_api_key(&provider) {
        Ok(removed) => removed,
        Err(err) => return Output::error(format!("tipple: failed to remove API key: {err}")),
    };
    let removed_plain = match clear_plaintext_key(&provider) {
        Ok(removed) => removed,
        Err(output) => return output,
    };
    if removed_stored {
        Output::ok(format!(
            "removed API key for {provider} from {description}\n"
        ))
    } else if removed_plain {
        Output::ok(format!(
            "removed plaintext API key for {provider} from {}\n",
            tipple_config::paths().config_file.display()
        ))
    } else {
        Output::ok(format!("no stored API key for {provider}\n"))
    }
}

fn auth_migrate_command() -> Output {
    let paths = tipple_config::paths();
    let mut config = match tipple_config::load_from(&paths.config_file) {
        Ok(config) => config,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    let providers: Vec<String> = config
        .providers
        .iter()
        .filter(|(_, entry)| {
            entry
                .api_key
                .as_deref()
                .map(|key| !key.trim().is_empty())
                .unwrap_or(false)
        })
        .map(|(name, _)| name.clone())
        .collect();
    if providers.is_empty() {
        return Output::ok("no plaintext API keys found in config.toml\n".to_string());
    }
    let store = tipple_config::default_store();
    let description = store.describe();
    let mut migrated = Vec::new();
    for provider in &providers {
        let Some(key) = config
            .providers
            .get(provider)
            .and_then(|entry| entry.api_key.clone())
        else {
            continue;
        };
        if let Err(err) = store.set(&tipple_config::secret_account(provider), key.trim()) {
            return Output::error(format!(
                "tipple: failed to store API key for {provider}: {err}"
            ));
        }
        if let Some(entry) = config.providers.get_mut(provider) {
            entry.api_key = None;
        }
        migrated.push(provider.clone());
    }
    if let Err(err) = tipple_config::save_to(&config, &paths.config_file) {
        return Output::error(format!("tipple: {err}"));
    }
    Output::ok(format!(
        "moved {} API key(s) from config.toml into {description}: {}\n",
        migrated.len(),
        migrated.join(", ")
    ))
}

fn update_error_notice(err: &tipple_updater::UpdateError) -> Option<String> {
    match err {
        tipple_updater::UpdateError::Http { status: 404, .. } => {
            Some("no published releases found (the update check will retry later)".to_string())
        }
        _ => None,
    }
}

async fn update_command(args: UpdateArgs) -> Output {
    let config = tipple_config::load().unwrap_or_default();
    if tipple_config::offline_mode(&config) {
        return Output::error(
            "tipple update: offline mode is enabled; network access is disabled".to_string(),
        );
    }
    let channel_name = args
        .channel
        .clone()
        .unwrap_or_else(|| config.general.update_channel.clone());
    let Some(channel) = tipple_updater::UpdateChannel::parse(&channel_name) else {
        return Output::error(format!(
            "tipple update: unknown channel `{channel_name}` (use stable, beta, or nightly)"
        ));
    };
    let client = tipple_updater::GitHubClient::new();
    let installed = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => return Output::error(format!("tipple update: cannot locate binary: {err}")),
    };
    let staging_dir = tipple_config::paths().update_staging_dir;
    let mut stdout = io::stdout().lock();
    let outcome = match tipple_updater::prepare_update_for_channel(
        &client,
        tipple_core::VERSION,
        channel,
        args.check,
        &installed,
        &staging_dir,
        &mut stdout,
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(err) => {
            if let Some(notice) = update_error_notice(&err) {
                let _ = writeln!(stdout, "{notice}");
                let _ = stdout.flush();
                return Output {
                    stdout: String::new(),
                    stderr: String::new(),
                    code: 0,
                };
            }
            return friendly_error_output(&err.to_string(), Some("github"), false);
        }
    };
    match outcome {
        tipple_updater::PrepareOutcome::UpToDate { .. }
        | tipple_updater::PrepareOutcome::Available(_) => Output {
            stdout: String::new(),
            stderr: String::new(),
            code: 0,
        },
        tipple_updater::PrepareOutcome::Staged(request) => {
            let _ = writeln!(stdout, "applying update to {}", request.target.display());
            let _ = stdout.flush();
            match tipple_updater::run_apply(&request) {
                Ok(status) if status.success() => Output {
                    stdout: String::new(),
                    stderr: String::new(),
                    code: 0,
                },
                Ok(status) => {
                    let restored =
                        tipple_updater::restore_installed_backup(&tipple_updater::RealFs, &request);
                    Output {
                        stdout: String::new(),
                        stderr: format!(
                            "tipple update: updater exited with {:?}{}\n",
                            status.code(),
                            if restored {
                                " (previous binary restored)"
                            } else {
                                ""
                            }
                        ),
                        code: 1,
                    }
                }
                Err(err) => {
                    let restored =
                        tipple_updater::restore_installed_backup(&tipple_updater::RealFs, &request);
                    let mut output = Output::error(format!("tipple update: {err}"));
                    if restored {
                        output.stderr =
                            format!("{}tipple update: previous binary restored\n", output.stderr);
                    }
                    output
                }
            }
        }
    }
}

pub fn format_sessions(summaries: &[tipple_session::SessionSummary]) -> String {
    if summaries.is_empty() {
        return "no saved sessions yet — start one with `tipple chat` or `tipple run \"<prompt>\"`\n"
            .to_string();
    }
    let mut out = String::new();
    for summary in summaries {
        let title = summary
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty());
        let marker = if summary.pinned { "* " } else { "" };
        let prefix = match title {
            Some(title) => format!("{marker}{title}  {}", summary.id),
            None => format!("{marker}{}", summary.id),
        };
        out.push_str(&format!(
            "{}  {}  {} msgs  {}  {}",
            prefix,
            summary.model,
            summary.message_count,
            format_timestamp(summary.updated_at),
            summary.cwd
        ));
        if let Some(folder) = summary
            .folder
            .as_deref()
            .map(str::trim)
            .filter(|folder| !folder.is_empty())
        {
            out.push_str(&format!("  [{folder}]"));
        }
        if !summary.tags.is_empty() {
            out.push_str(&format!("  #{}", summary.tags.join(" #")));
        }
        out.push('\n');
    }
    out
}

fn narrow_search_results(
    results: Vec<tipple_session::SessionSearchResult>,
    allowed: Option<std::collections::HashSet<String>>,
) -> Vec<tipple_session::SessionSearchResult> {
    match allowed {
        Some(ids) => results
            .into_iter()
            .filter(|result| ids.contains(&result.session_id))
            .collect(),
        None => results,
    }
}

fn summarize_session_folders(
    summaries: &[tipple_session::SessionSummary],
) -> (Vec<(String, usize)>, usize) {
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut unfiled = 0usize;
    for summary in summaries {
        match summary.folder.as_deref().map(str::trim) {
            Some(folder) if !folder.is_empty() => {
                *counts.entry(folder.to_string()).or_insert(0) += 1
            }
            _ => unfiled += 1,
        }
    }
    let mut folders: Vec<(String, usize)> = counts.into_iter().collect();
    folders.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    (folders, unfiled)
}

fn format_session_folders(folders: &[(String, usize)], unfiled: usize) -> String {
    let plural = |count: usize| if count == 1 { "" } else { "s" };
    if folders.is_empty() {
        return format!(
            "no session folders yet ({unfiled} unfiled session{}).\n",
            plural(unfiled)
        );
    }
    let width = folders
        .iter()
        .map(|(folder, _)| folder.chars().count())
        .chain(std::iter::once("unfiled".len()))
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for (folder, count) in folders {
        out.push_str(&format!(
            "{folder:<width$}  {count} session{}\n",
            plural(*count)
        ));
    }
    out.push_str(&format!(
        "{:<width$}  {unfiled} session{}\n",
        "unfiled",
        plural(unfiled)
    ));
    out
}

fn session_matches_text(summary: &tipple_session::SessionSummary, needle: &str) -> bool {
    let contains = |value: &str| value.to_ascii_lowercase().contains(needle);
    if [
        summary.id.as_str(),
        summary.model.as_str(),
        summary.cwd.as_str(),
        summary.title.as_deref().unwrap_or(""),
        summary.label.as_deref().unwrap_or(""),
        summary.folder.as_deref().unwrap_or(""),
    ]
    .iter()
    .any(|value| contains(value))
    {
        return true;
    }
    summary.tags.iter().any(|tag| contains(tag.as_str()))
}

fn filter_sessions(
    summaries: Vec<tipple_session::SessionSummary>,
    tags: &[String],
    folder: Option<&str>,
    unfiled: bool,
    search: Option<&str>,
    pinned: bool,
) -> Vec<tipple_session::SessionSummary> {
    let wanted_tags: Vec<String> = tags
        .iter()
        .map(|tag| tag.trim().trim_start_matches('#').to_ascii_lowercase())
        .filter(|tag| !tag.is_empty())
        .collect();
    let wanted_folder = folder.map(str::trim).filter(|value| !value.is_empty());
    let needle = search
        .map(|text| text.trim().to_ascii_lowercase())
        .filter(|text| !text.is_empty());
    summaries
        .into_iter()
        .filter(|summary| {
            if pinned && !summary.pinned {
                return false;
            }
            if unfiled && summary.folder.is_some() {
                return false;
            }
            if let Some(folder) = wanted_folder {
                let matches = summary
                    .folder
                    .as_deref()
                    .map(|value| value.eq_ignore_ascii_case(folder))
                    .unwrap_or(false);
                if !matches {
                    return false;
                }
            }
            if let Some(needle) = &needle {
                if !session_matches_text(summary, needle) {
                    return false;
                }
            }
            wanted_tags.iter().all(|tag| {
                summary
                    .tags
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(tag))
            })
        })
        .collect()
}

pub fn format_transcript_diff(
    diff: &tipple_session::TranscriptDiff,
    only_changes: bool,
    max_chars: usize,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("diff {} -> {}\n", diff.left.id, diff.right.id));
    out.push_str(&format_transcript_side("left ", &diff.left));
    out.push_str(&format_transcript_side("right", &diff.right));
    out.push_str(&format!(
        "steps: {} identical, {} changed, {} removed, {} added\n",
        diff.same, diff.changed, diff.removed, diff.added
    ));
    if diff.identical() {
        out.push_str("transcripts are identical\n");
        return out;
    }
    for entry in &diff.entries {
        if only_changes && entry.op == tipple_session::DiffOp::Same {
            continue;
        }
        let left = entry
            .left
            .as_deref()
            .map(|text| truncate_display(text, max_chars));
        let right = entry
            .right
            .as_deref()
            .map(|text| truncate_display(text, max_chars));
        match entry.op {
            tipple_session::DiffOp::Same => {
                out.push_str(&format!(
                    "  {} {}: {}\n",
                    entry.role,
                    entry.kind,
                    left.unwrap_or_default()
                ));
            }
            tipple_session::DiffOp::Changed => {
                out.push_str(&format!(
                    "- {} {}: {}\n+ {} {}: {}\n",
                    entry.role,
                    entry.kind,
                    left.unwrap_or_default(),
                    entry.role,
                    entry.kind,
                    right.unwrap_or_default()
                ));
            }
            tipple_session::DiffOp::Removed => {
                out.push_str(&format!(
                    "- {} {}: {}\n",
                    entry.role,
                    entry.kind,
                    left.unwrap_or_default()
                ));
            }
            tipple_session::DiffOp::Added => {
                out.push_str(&format!(
                    "+ {} {}: {}\n",
                    entry.role,
                    entry.kind,
                    right.unwrap_or_default()
                ));
            }
        }
    }
    out
}

fn format_transcript_side(label: &str, side: &tipple_session::TranscriptSide) -> String {
    let title = side
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("untitled");
    let cost = side
        .cost_usd
        .map(|cost| format!("  ${cost:.4}"))
        .unwrap_or_default();
    format!(
        "{label} {}  {title}  {}  {} msgs  {} steps  {} turns  {}/{} tokens{cost}\n",
        side.id,
        side.model,
        side.messages,
        side.steps,
        side.turns,
        side.usage.input_tokens,
        side.usage.output_tokens
    )
}

fn truncate_display(text: &str, max_chars: usize) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if max_chars == 0 {
        return compact;
    }
    if compact.chars().count() <= max_chars {
        return compact;
    }
    let mut truncated: String = compact.chars().take(max_chars).collect();
    truncated.push('…');
    truncated
}

pub fn format_hooks(entries: &[tipple_config::HookEntry]) -> String {
    if entries.is_empty() {
        return "no hooks configured\n".to_string();
    }
    let mut out = String::new();
    for entry in entries {
        let matcher = if entry.matcher.trim().is_empty() {
            "*"
        } else {
            entry.matcher.trim()
        };
        out.push_str(&format!(
            "{:<16} {:<14} {:>6}ms  {}\n",
            entry.event.as_str(),
            matcher,
            entry.timeout,
            entry.command
        ));
    }
    out
}

fn format_hooks_report(
    outcome: &tipple_loop::HookOutcome,
    event: &str,
    tool: Option<&str>,
) -> String {
    let mut out = String::new();
    if outcome.reports.is_empty() {
        let target = tool.map_or(String::new(), |name| format!(" for tool {name}"));
        out.push_str(&format!("no matching hooks for {event}{target}\n"));
        return out;
    }
    for report in &outcome.reports {
        let matcher = if report.matcher.trim().is_empty() {
            "*"
        } else {
            report.matcher.trim()
        };
        out.push_str(&format!(
            "[{}] {} ({}) {}\n",
            report.status.as_str(),
            report.event.as_str(),
            matcher,
            report.command
        ));
        if let Some(message) = &report.message {
            out.push_str(&format!("  reason: {message}\n"));
        }
        if let Some(context) = &report.context {
            out.push_str(&format!("  context: {context}\n"));
        }
    }
    for warning in &outcome.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    out
}

async fn hooks_command(args: HooksArgs) -> Output {
    let config = match tipple_config::load() {
        Ok(config) => config,
        Err(err) => return Output::error(format!("tipple hooks: {err}")),
    };
    let hooks = tipple_config::effective_hooks(&config.hooks, &tipple_config::paths().config_dir);
    match args.action.unwrap_or(HooksAction::List) {
        HooksAction::List => {
            let engine = tipple_loop::HookEngine::from_config(&hooks);
            Output::ok(format_hooks(&engine.list()))
        }
        HooksAction::Test { event, tool } => {
            let Some(parsed) = tipple_config::HookEvent::parse(&event) else {
                return Output::error(format!(
                    "tipple hooks test: unknown event `{event}` (expected one of: {})",
                    tipple_config::HOOK_EVENTS.join(", ")
                ));
            };
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let registry = tipple_tools::ToolRegistry::from_config_in(&config, &cwd);
            let engine = tipple_loop::HookEngine::from_config(&hooks);
            let target = tool.clone().unwrap_or_else(|| parsed.as_str().to_string());
            let mut payload = serde_json::json!({
                "event": parsed.as_str(),
                "session_id": "test-session",
                "cwd": cwd.display().to_string(),
                "recent_context": []
            });
            if let Some(name) = &tool {
                payload["tool_name"] = serde_json::json!(name);
                payload["tool_args"] =
                    serde_json::json!({"path": "example.txt", "content": "sample"});
            }
            if parsed == tipple_config::HookEvent::UserPromptSubmit {
                payload["prompt"] = serde_json::json!("sample prompt");
            }
            if parsed == tipple_config::HookEvent::PostToolUse {
                payload["tool_result"] = serde_json::json!("sample result");
                payload["tool_is_error"] = serde_json::json!(false);
            }
            if parsed == tipple_config::HookEvent::AgentStop {
                payload["stop_reason"] = serde_json::json!("EndTurn");
            }
            let outcome = engine
                .run(
                    parsed,
                    Some("test-session"),
                    &target,
                    payload,
                    registry.sandbox(),
                )
                .await;
            Output::ok(format_hooks_report(
                &outcome,
                parsed.as_str(),
                tool.as_deref(),
            ))
        }
    }
}

fn format_timestamp(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}")
}

pub fn format_session_search(results: &[tipple_session::SessionSearchResult]) -> String {
    if results.is_empty() {
        return "no matching sessions\n".to_string();
    }
    let mut out = String::new();
    for (rank, result) in results.iter().enumerate() {
        let label = match result
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            Some(title) => format!("{title}  {}", result.session_id),
            None => result.session_id.clone(),
        };
        out.push_str(&format!(
            "{}. {}  score {:.2}  {}  turn #{}\n    {}\n",
            rank + 1,
            label,
            result.score,
            format_timestamp(result.last_used),
            result.message_index + 1,
            result.snippet.trim()
        ));
    }
    out
}

pub fn format_session_search_json(results: &[tipple_session::SessionSearchResult]) -> String {
    let rows: Vec<serde_json::Value> = results
        .iter()
        .enumerate()
        .map(|(rank, result)| {
            serde_json::json!({
                "rank": rank + 1,
                "session_id": result.session_id,
                "title": result.title,
                "score": result.score,
                "message_index": result.message_index,
                "last_used": result.last_used,
                "snippet": result.snippet,
            })
        })
        .collect();
    serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".to_string())
}

fn session_search_filter(
    cwd: Option<String>,
    model: Option<String>,
    since: Option<u64>,
) -> tipple_session::SessionSearchFilter {
    tipple_session::SessionSearchFilter {
        cwd,
        model,
        since: since.map(|days| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_millis() as u64)
                .unwrap_or(0);
            now.saturating_sub(days.saturating_mul(86_400_000))
        }),
    }
}

fn skipped_session_warnings(skipped: &[tipple_session::SkippedSession]) -> String {
    skipped
        .iter()
        .map(|session| {
            format!(
                "warning: skipped unreadable session {}: {}\n",
                session.id, session.reason
            )
        })
        .collect()
}

fn sessions_error(message: impl std::fmt::Display) -> Output {
    let text = message.to_string();
    if text.starts_with("session not found: ") {
        Output::error(format!(
            "tipple sessions: {text} (list saved sessions with `tipple sessions list`)"
        ))
    } else {
        Output::error(format!("tipple sessions: {text}"))
    }
}

async fn sessions_command(args: SessionsArgs) -> Output {
    let store = tipple_session::SessionStore::default_store();
    if let Some(action) = args.action {
        return match action {
            SessionsAction::List {
                live,
                tags,
                folder,
                unfiled,
                search,
                pinned,
            } => {
                if live {
                    Output::ok(format_live_sessions(&tipple_server::live::list()))
                } else {
                    match store.list_with_skipped() {
                        Ok((summaries, skipped)) => {
                            let mut output = Output::ok(format_sessions(&filter_sessions(
                                summaries,
                                &tags,
                                folder.as_deref(),
                                unfiled,
                                search.as_deref(),
                                pinned,
                            )));
                            output.stderr = skipped_session_warnings(&skipped);
                            output
                        }
                        Err(err) => sessions_error(err),
                    }
                }
            }
            SessionsAction::Folders { json } => match store.list_with_skipped() {
                Ok((summaries, skipped)) => {
                    let (folders, unfiled) = summarize_session_folders(&summaries);
                    let mut output = if json {
                        let entries: Vec<serde_json::Value> = folders
                            .iter()
                            .map(|(folder, count)| {
                                serde_json::json!({"folder": folder, "sessions": count})
                            })
                            .collect();
                        Output::ok(format!(
                            "{}\n",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "folders": entries,
                                "unfiled": unfiled,
                            }))
                            .unwrap_or_else(|_| "{}".to_string())
                        ))
                    } else {
                        Output::ok(format_session_folders(&folders, unfiled))
                    };
                    output.stderr = skipped_session_warnings(&skipped);
                    output
                }
                Err(err) => sessions_error(err),
            },
            SessionsAction::Tag { id, tags } => match session_tag_command(&store, &id, &tags, true)
            {
                Ok(message) => Output::ok(message),
                Err(err) => sessions_error(err),
            },
            SessionsAction::Untag { id, tags } => {
                match session_tag_command(&store, &id, &tags, false) {
                    Ok(message) => Output::ok(message),
                    Err(err) => sessions_error(err),
                }
            }
            SessionsAction::Pin { id } => match session_pin_command(&store, &id, true) {
                Ok(message) => Output::ok(message),
                Err(err) => sessions_error(err),
            },
            SessionsAction::Unpin { id } => match session_pin_command(&store, &id, false) {
                Ok(message) => Output::ok(message),
                Err(err) => sessions_error(err),
            },
            SessionsAction::Folder { id, name } => {
                match session_folder_command(&store, &id, name.as_deref()) {
                    Ok(message) => Output::ok(message),
                    Err(err) => sessions_error(err),
                }
            }
            SessionsAction::Bookmarks { id } => match store.load(&id) {
                Ok(state) => Output::ok(format_session_bookmarks(&state)),
                Err(err) => sessions_error(err),
            },
            SessionsAction::Bookmark {
                id,
                message_index,
                label,
            } => match session_bookmark_command(&store, &id, message_index, label.as_deref()) {
                Ok(message) => Output::ok(message),
                Err(err) => sessions_error(err),
            },
            SessionsAction::Unbookmark { id, message_index } => {
                match session_unbookmark_command(&store, &id, message_index) {
                    Ok(message) => Output::ok(message),
                    Err(err) => sessions_error(err),
                }
            }
            SessionsAction::Long { id } => resume_long_session_command(&id).await,
            SessionsAction::Export { id, format, output } => {
                let lower = format.trim().to_ascii_lowercase();
                let rendered: Result<Vec<u8>, String> = match lower.as_str() {
                    "json" => store
                        .export_json(&id)
                        .map(String::into_bytes)
                        .map_err(|err| err.to_string()),
                    "md" | "markdown" => store
                        .export_markdown(&id)
                        .map(String::into_bytes)
                        .map_err(|err| err.to_string()),
                    "openai" => store
                        .export_openai(&id)
                        .map(String::into_bytes)
                        .map_err(|err| err.to_string()),
                    "anthropic" => store
                        .export_anthropic(&id)
                        .map(String::into_bytes)
                        .map_err(|err| err.to_string()),
                    "html" => store
                        .load(&id)
                        .map(|state| {
                            let theme_name = load_config()
                                .map(|config| config.general.theme)
                                .unwrap_or_default();
                            let theme = tipple_tui::theme::theme_by_name(&theme_name);
                            tipple_tui::export_html::render_session_html(&state, &theme)
                                .into_bytes()
                        })
                        .map_err(|err| err.to_string()),
                    "cast" | "asciinema" => store
                        .export_cast(&id)
                        .map(String::into_bytes)
                        .map_err(|err| err.to_string()),
                    "pdf" => store
                        .load(&id)
                        .map(|state| tipple_tui::export_pdf::render_session_pdf(&state))
                        .map_err(|err| err.to_string()),
                    other => {
                        return Output::usage(format!(
                            "tipple sessions: unknown format: {other} (use json, md, html, cast, openai, anthropic, or pdf)"
                        ))
                    }
                };
                let contents = match rendered {
                    Ok(contents) => contents,
                    Err(err) => return sessions_error(err),
                };
                match output {
                    Some(path) => {
                        if let Err(err) = std::fs::write(&path, &contents) {
                            return sessions_error(err);
                        }
                        Output::ok(format!("exported session {id} to {}\n", path.display()))
                    }
                    None => match String::from_utf8(contents) {
                        Ok(text) => Output::ok(format!("{text}\n")),
                        Err(_) => Output::error(
                            "tipple sessions: binary exports need an output file (-o <path>)"
                                .to_string(),
                        ),
                    },
                }
            }
            SessionsAction::Compact { id, write, json } => match store.compact(&id, write) {
                Ok(outcome) => {
                    if json {
                        let body = serde_json::json!({
                            "id": outcome.id,
                            "messages": outcome.messages,
                            "lines_before": outcome.lines_before,
                            "lines_after": outcome.lines_after,
                            "bytes_before": outcome.bytes_before,
                            "bytes_after": outcome.bytes_after,
                            "written": outcome.written,
                        });
                        Output::ok(format!("{body}\n"))
                    } else if outcome.written {
                        Output::ok(format!(
                            "compacted session {}: {} lines -> {} lines ({} -> {} bytes)\n",
                            outcome.id,
                            outcome.lines_before,
                            outcome.lines_after,
                            outcome.bytes_before,
                            outcome.bytes_after
                        ))
                    } else if outcome.lines_after < outcome.lines_before {
                        Output::ok(format!(
                            "session {} can shrink from {} to {} lines ({} -> {} bytes); pass --write to rewrite it\n",
                            outcome.id,
                            outcome.lines_before,
                            outcome.lines_after,
                            outcome.bytes_before,
                            outcome.bytes_after
                        ))
                    } else {
                        Output::ok(format!(
                            "session {} has no superseded records to drop\n",
                            outcome.id
                        ))
                    }
                }
                Err(err) => sessions_error(err),
            },
            SessionsAction::Import { file, format } => {
                let lower = format.trim().to_ascii_lowercase();
                let result = match lower.as_str() {
                    "json" | "native" | "tippletree" => store.import_json_from(&file),
                    "auto" | "" => store.import_auto_from(&file),
                    "openai" | "anthropic" => store.import_messages_from(&file, &lower),
                    other => {
                        return Output::usage(format!(
                            "tipple sessions: unknown format: {other} (use auto, json, openai, or anthropic)"
                        ))
                    }
                };
                match result {
                    Ok(session) => Output::ok(format!("imported session {}\n", session.id())),
                    Err(err) => sessions_error(err),
                }
            }
            SessionsAction::Search {
                query,
                cwd,
                model,
                since,
                limit,
                json,
            } => {
                let query = query.join(" ");
                let filter = session_search_filter(cwd, model, since);
                return match store.search_limited(&query, &filter, limit) {
                    Ok(results) if json => {
                        Output::ok(format!("{}\n", format_session_search_json(&results)))
                    }
                    Ok(results) => Output::ok(format_session_search(&results)),
                    Err(err) => sessions_error(err),
                };
            }
            SessionsAction::Fork {
                id,
                at_turn,
                at_message,
                name,
            } => {
                let forked = match at_message {
                    Some(index) => store.fork_session_at_message(&id, index, name.as_deref()),
                    None => store.fork_session(&id, at_turn, name.as_deref()),
                };
                match forked {
                    Ok(fork) => Output::ok(format!(
                        "forked session {id} -> {} ({}, turn {}, {} message{})\n",
                        fork.session.id(),
                        fork.label,
                        fork.at_turn,
                        fork.kept_messages,
                        if fork.kept_messages == 1 { "" } else { "s" }
                    )),
                    Err(err) => Output::error(format!("tipple sessions fork: {err}")),
                }
            }
            SessionsAction::Forks { id, json } => {
                let forks = match store.forks_of(&id) {
                    Ok(forks) => forks,
                    Err(err) => return Output::error(format!("tipple sessions forks: {err}")),
                };
                if json {
                    let entries: Vec<serde_json::Value> = forks
                        .iter()
                        .map(|summary| fork_summary_json(&store, summary))
                        .collect();
                    return Output::ok(format!(
                        "{}\n",
                        serde_json::to_string_pretty(
                            &serde_json::json!({ "sessionId": id, "forks": entries })
                        )
                        .unwrap_or_default()
                    ));
                }
                Output::ok(format_forks(&store, &id, &forks))
            }
            SessionsAction::Compare { a, b, json } => compare_sessions(&store, &a, &b, json),
            SessionsAction::Reindex => match store.reindex() {
                Ok(stats) => Output::ok(format!(
                    "indexed {} session{} ({} documents, {} terms)\n",
                    stats.sessions,
                    if stats.sessions == 1 { "" } else { "s" },
                    stats.documents,
                    stats.terms
                )),
                Err(err) => sessions_error(err),
            },
            SessionsAction::Rm { id } => match store.delete(&id) {
                Ok(()) => Output::ok(format!("removed session {id}\n")),
                Err(err) => sessions_error(err),
            },
            SessionsAction::Prune { older_than } => match store.prune_days(older_than) {
                Ok(removed) if removed.is_empty() => Output::ok("no sessions pruned\n".to_string()),
                Ok(removed) => Output::ok(format!(
                    "pruned {} session{}: {}\n",
                    removed.len(),
                    if removed.len() == 1 { "" } else { "s" },
                    removed.join(", ")
                )),
                Err(err) => sessions_error(err),
            },
            SessionsAction::Diff {
                left,
                right,
                json,
                only_changes,
                include_thinking,
                ignore_whitespace,
                max_chars,
                output,
            } => {
                let left_state = match store.load(&left) {
                    Ok(state) => state,
                    Err(err) => return sessions_error(err),
                };
                let right_state = match store.load(&right) {
                    Ok(state) => state,
                    Err(err) => return sessions_error(err),
                };
                let options = tipple_session::DiffOptions {
                    include_thinking,
                    ignore_whitespace,
                };
                let diff = tipple_session::diff_transcripts(&left_state, &right_state, &options);
                let contents = if json {
                    serde_json::to_string_pretty(&diff).unwrap_or_else(|_| "{}".to_string())
                } else {
                    format_transcript_diff(&diff, only_changes, max_chars)
                };
                match output {
                    Some(path) => {
                        if let Err(err) = std::fs::write(&path, &contents) {
                            return sessions_error(err);
                        }
                        Output::ok(format!("wrote diff to {}\n", path.display()))
                    }
                    None => Output::ok(format!("{contents}\n")),
                }
            }
        };
    }
    if let Some(query) = &args.search {
        let filter = session_search_filter(args.cwd.clone(), args.model.clone(), args.since);
        let narrowed =
            !args.tags.is_empty() || args.folder.is_some() || args.unfiled || args.pinned;
        let allowed = if narrowed {
            match store.list() {
                Ok(summaries) => Some(
                    filter_sessions(
                        summaries,
                        &args.tags,
                        args.folder.as_deref(),
                        args.unfiled,
                        None,
                        args.pinned,
                    )
                    .into_iter()
                    .map(|summary| summary.id)
                    .collect::<std::collections::HashSet<String>>(),
                ),
                Err(err) => return sessions_error(err),
            }
        } else {
            None
        };
        return match store.search_with(query, &filter) {
            Ok(results) => Output::ok(format_session_search(&narrow_search_results(
                results, allowed,
            ))),
            Err(err) => sessions_error(err),
        };
    }
    if args.live {
        return Output::ok(format_live_sessions(&tipple_server::live::list()));
    }
    match store.list() {
        Ok(summaries) => Output::ok(format_sessions(&filter_sessions(
            summaries,
            &args.tags,
            args.folder.as_deref(),
            args.unfiled,
            None,
            args.pinned,
        ))),
        Err(err) => sessions_error(err),
    }
}

fn session_tag_command(
    store: &tipple_session::SessionStore,
    id: &str,
    tags: &[String],
    add: bool,
) -> Result<String, tipple_session::SessionError> {
    let session = store.open(id)?;
    let mut current = session.state()?.tags;
    if add {
        current.extend(tags.iter().cloned());
    } else {
        let remove: Vec<String> = tags
            .iter()
            .map(|tag| tag.trim().trim_start_matches('#').to_ascii_lowercase())
            .filter(|tag| !tag.is_empty())
            .collect();
        current.retain(|existing| {
            !remove
                .iter()
                .any(|tag| tag.eq_ignore_ascii_case(existing.as_str()))
        });
    }
    session.set_tags(&current)?;
    let updated = session.state()?.tags;
    Ok(if updated.is_empty() {
        format!("session {id} has no tags\n")
    } else {
        format!("session {id} tags: {}\n", updated.join(", "))
    })
}

fn session_pin_command(
    store: &tipple_session::SessionStore,
    id: &str,
    pinned: bool,
) -> Result<String, tipple_session::SessionError> {
    let session = store.open(id)?;
    session.set_pinned(pinned)?;
    Ok(if pinned {
        format!("pinned session {id}\n")
    } else {
        format!("unpinned session {id}\n")
    })
}

fn session_folder_command(
    store: &tipple_session::SessionStore,
    id: &str,
    name: Option<&str>,
) -> Result<String, tipple_session::SessionError> {
    let session = store.open(id)?;
    session.set_folder(name)?;
    Ok(
        match name.map(str::trim).filter(|value| !value.is_empty()) {
            Some(name) => format!("session {id} folder: {name}\n"),
            None => format!("cleared folder for session {id}\n"),
        },
    )
}

fn session_bookmark_command(
    store: &tipple_session::SessionStore,
    id: &str,
    message_index: usize,
    label: Option<&str>,
) -> Result<String, tipple_session::SessionError> {
    let session = store.open(id)?;
    let label = label.map(str::trim).filter(|value| !value.is_empty());
    let label = match label {
        Some(label) => label.to_string(),
        None => {
            let state = session.state()?;
            state
                .messages
                .get(message_index)
                .map(|message| {
                    message
                        .text()
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .chars()
                        .take(48)
                        .collect::<String>()
                })
                .unwrap_or_default()
        }
    };
    session.add_bookmark(message_index, &label)?;
    Ok(format!(
        "bookmarked message {message_index} in session {id}\n"
    ))
}

fn session_unbookmark_command(
    store: &tipple_session::SessionStore,
    id: &str,
    message_index: usize,
) -> Result<String, tipple_session::SessionError> {
    let session = store.open(id)?;
    session.remove_bookmark(message_index)?;
    Ok(format!(
        "removed bookmark for message {message_index} in session {id}\n"
    ))
}

fn format_session_bookmarks(state: &tipple_session::SessionState) -> String {
    if state.bookmarks.is_empty() {
        return format!("no bookmarks in session {}\n", state.id);
    }
    let mut out = String::new();
    for bookmark in &state.bookmarks {
        let label = if bookmark.label.trim().is_empty() {
            "(no label)"
        } else {
            bookmark.label.trim()
        };
        out.push_str(&format!("{}  {}\n", bookmark.message_index, label));
    }
    out
}

pub fn fork_summary_json(
    store: &tipple_session::SessionStore,
    summary: &tipple_session::SessionSummary,
) -> serde_json::Value {
    let state = store.load(&summary.id).ok();
    let last_answer = state.as_ref().and_then(tipple_session::last_assistant_text);
    let files = state
        .as_ref()
        .map(tipple_session::changed_files)
        .unwrap_or_default();
    let usage = state
        .as_ref()
        .map(|value| value.usage.clone())
        .unwrap_or_default();
    let cost = state.as_ref().and_then(|value| value.cost_usd);
    serde_json::json!({
        "id": summary.id,
        "label": summary.label,
        "title": summary.title,
        "originId": summary.origin_id,
        "messageCount": summary.message_count,
        "updatedAt": summary.updated_at,
        "lastAnswer": last_answer,
        "changedFiles": files,
        "usage": {
            "inputTokens": usage.input_tokens,
            "outputTokens": usage.output_tokens
        },
        "costUsd": cost
    })
}

pub fn format_forks(
    store: &tipple_session::SessionStore,
    parent: &str,
    forks: &[tipple_session::SessionSummary],
) -> String {
    if forks.is_empty() {
        return format!("no forks for session {parent}\n");
    }
    let mut out = format!("forks of {parent}\n");
    for summary in forks {
        let state = store.load(&summary.id).ok();
        let label = summary
            .label
            .clone()
            .or_else(|| summary.title.clone())
            .unwrap_or_else(|| "fork".to_string());
        let answer = state
            .as_ref()
            .and_then(tipple_session::last_assistant_text)
            .unwrap_or_else(|| "(no answer yet)".to_string());
        let first_line: String = answer
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(100)
            .collect();
        let usage = state
            .as_ref()
            .map(|value| value.usage.clone())
            .unwrap_or_default();
        let cost = state
            .as_ref()
            .and_then(|value| value.cost_usd)
            .map(|value| format!(" · ${value:.4}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "  {} [{}] {} in / {} out tokens{cost}\n    answer: {}\n",
            summary.id, label, usage.input_tokens, usage.output_tokens, first_line
        ));
    }
    out
}

fn wrap_chars(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut current = String::new();
        for word in raw.split_whitespace() {
            if !current.is_empty() && current.chars().count() + 1 + word.chars().count() > width {
                lines.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub fn format_compare(
    store: &tipple_session::SessionStore,
    a: &str,
    b: &str,
) -> Result<String, String> {
    let state_a = store.load(a).map_err(|err| err.to_string())?;
    let state_b = store.load(b).map_err(|err| err.to_string())?;
    let label = |state: &tipple_session::SessionState| {
        state
            .label
            .clone()
            .or_else(|| state.title.clone())
            .unwrap_or_else(|| state.id.clone())
    };
    let label_a = label(&state_a);
    let label_b = label(&state_b);
    let answer_a = tipple_session::last_assistant_text(&state_a)
        .unwrap_or_else(|| "(no answer yet)".to_string());
    let answer_b = tipple_session::last_assistant_text(&state_b)
        .unwrap_or_else(|| "(no answer yet)".to_string());
    let lines_a = wrap_chars(&answer_a, 44);
    let lines_b = wrap_chars(&answer_b, 44);
    let rows = lines_a.len().max(lines_b.len());
    let mut out = format!(
        "{:<44} | {}\n",
        format!("{a} ({label_a})"),
        format!("{b} ({label_b})")
    );
    out.push_str(&format!("{} | {}\n", "-".repeat(44), "-".repeat(44)));
    for index in 0..rows {
        let left = lines_a.get(index).map(String::as_str).unwrap_or("");
        let right = lines_b.get(index).map(String::as_str).unwrap_or("");
        out.push_str(&format!("{left:<44} | {right}\n"));
    }
    let files_a: std::collections::BTreeSet<String> = tipple_session::changed_files(&state_a)
        .into_iter()
        .collect();
    let files_b: std::collections::BTreeSet<String> = tipple_session::changed_files(&state_b)
        .into_iter()
        .collect();
    let only_a: Vec<&String> = files_a.difference(&files_b).collect();
    let only_b: Vec<&String> = files_b.difference(&files_a).collect();
    let shared: Vec<&String> = files_a.intersection(&files_b).collect();
    out.push_str(&format!(
        "files changed: only {label_a}: {} | only {label_b}: {} | shared: {}\n",
        if only_a.is_empty() {
            "-".to_string()
        } else {
            only_a
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        },
        if only_b.is_empty() {
            "-".to_string()
        } else {
            only_b
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        },
        if shared.is_empty() {
            "-".to_string()
        } else {
            shared
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
    ));
    let turns = tipple_session::compare_turns(&state_a, &state_b);
    out.push_str(&format!(
        "turns: {} same, {} changed | only {label_a}: {} | only {label_b}: {}\n",
        turns.same, turns.changed, turns.removed, turns.added
    ));
    for entry in &turns.entries {
        match entry.op {
            tipple_session::DiffOp::Changed => out.push_str(&format!(
                "  ~ turn {} ({label_a}): \"{}\" | turn {} ({label_b}): \"{}\"\n",
                entry.left_turn.unwrap_or(0),
                truncate_display(entry.left_prompt.as_deref().unwrap_or_default(), 44),
                entry.right_turn.unwrap_or(0),
                truncate_display(entry.right_prompt.as_deref().unwrap_or_default(), 44)
            )),
            tipple_session::DiffOp::Removed => out.push_str(&format!(
                "  - turn {} ({label_a}): \"{}\"\n",
                entry.left_turn.unwrap_or(0),
                truncate_display(entry.left_prompt.as_deref().unwrap_or_default(), 44)
            )),
            tipple_session::DiffOp::Added => out.push_str(&format!(
                "  + turn {} ({label_b}): \"{}\"\n",
                entry.right_turn.unwrap_or(0),
                truncate_display(entry.right_prompt.as_deref().unwrap_or_default(), 44)
            )),
            tipple_session::DiffOp::Same => {}
        }
    }
    out.push_str(&format!(
        "tokens: {label_a} {} in / {} out{} | {label_b} {} in / {} out{}\n",
        state_a.usage.input_tokens,
        state_a.usage.output_tokens,
        state_a
            .cost_usd
            .map(|value| format!(" (${value:.4})"))
            .unwrap_or_default(),
        state_b.usage.input_tokens,
        state_b.usage.output_tokens,
        state_b
            .cost_usd
            .map(|value| format!(" (${value:.4})"))
            .unwrap_or_default()
    ));
    Ok(out)
}

fn compare_sessions(store: &tipple_session::SessionStore, a: &str, b: &str, json: bool) -> Output {
    if json {
        let state_a = match store.load(a) {
            Ok(state) => state,
            Err(err) => return Output::error(format!("tipple sessions compare: {err}")),
        };
        let state_b = match store.load(b) {
            Ok(state) => state,
            Err(err) => return Output::error(format!("tipple sessions compare: {err}")),
        };
        let turns = tipple_session::compare_turns(&state_a, &state_b);
        let files = tipple_session::compare_touched_files(&state_a, &state_b);
        let body = serde_json::json!({
            "a": {
                "id": state_a.id,
                "label": state_a.label,
                "lastAnswer": tipple_session::last_assistant_text(&state_a),
                "changedFiles": tipple_session::changed_files(&state_a),
                "usage": { "inputTokens": state_a.usage.input_tokens, "outputTokens": state_a.usage.output_tokens },
                "costUsd": state_a.cost_usd
            },
            "b": {
                "id": state_b.id,
                "label": state_b.label,
                "lastAnswer": tipple_session::last_assistant_text(&state_b),
                "changedFiles": tipple_session::changed_files(&state_b),
                "usage": { "inputTokens": state_b.usage.input_tokens, "outputTokens": state_b.usage.output_tokens },
                "costUsd": state_b.cost_usd
            },
            "turns": turns,
            "files": {
                "onlyA": files.only_left,
                "onlyB": files.only_right,
                "shared": files.shared
            }
        });
        return Output::ok(format!(
            "{}\n",
            serde_json::to_string_pretty(&body).unwrap_or_default()
        ));
    }
    match format_compare(store, a, b) {
        Ok(text) => Output::ok(text),
        Err(err) => Output::error(format!("tipple sessions compare: {err}")),
    }
}

pub fn format_live_sessions(sessions: &[tipple_server::live::LiveSession]) -> String {
    if sessions.is_empty() {
        return "no live sessions\n".to_string();
    }
    let mut out = String::new();
    out.push_str("id  status  pid  host  model  attached  transport\n");
    for session in sessions {
        out.push_str(&format!(
            "{}  {}  {}  {}  {}/{}  {}  {}",
            session.session_id,
            session.status,
            session.pid,
            session.host,
            session.provider,
            session.model,
            session.attached_clients,
            session.transport
        ));
        if let Some(url) = &session.url {
            out.push_str(&format!("  {url}"));
        }
        out.push('\n');
    }
    out
}

async fn resume_long_session_command(id: &str) -> Output {
    let Some(state) = tipple_loop::load_long_session_state(id, None) else {
        return Output::error(format!(
            "tipple sessions long: no long session state for {id} (start one with `tipple run --long`)"
        ));
    };
    let store = tipple_session::SessionStore::default_store();
    let session_state = match store.resume(id) {
        Ok(state) => state,
        Err(err) => return Output::error(format!("tipple sessions long: {err}")),
    };
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let cwd = PathBuf::from(&session_state.cwd);
    let registry = tipple_provider::ProviderRegistry::from_config(&config);
    let provider_name = select_provider(&config, &registry.names(), None);
    let provider = match registry.resolve(&provider_name) {
        Ok(provider) => provider,
        Err(err) => return Output::error(format!("tipple sessions long: {err}")),
    };
    let model = select_model(&config, &provider_name, Some(&session_state.model));
    let tools = tool_registry_in(&config, &cwd);
    let loop_cfg = loop_config(
        &provider_name,
        &model,
        state.config.max_turns_per_tick.max(1),
    );
    let session = match store.open(id) {
        Ok(session) => std::sync::Arc::new(session),
        Err(err) => return Output::error(format!("tipple sessions long: {err}")),
    };
    let options = tipple_loop::LongSessionOptions {
        session_id: id.to_string(),
        goal: state.goal.clone(),
        prompt: state.prompt.clone(),
        config: state.config.clone(),
        state_dir: None,
        session: Some(session),
    };
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    let code = run::stream_long_session(
        provider,
        tools,
        loop_cfg,
        cwd,
        session_state.messages,
        options,
        false,
        Some(config),
        tipple_loop::Cancellation::new(),
        &mut stdout,
        &mut stderr,
    )
    .await;
    Output {
        stdout: String::new(),
        stderr: String::new(),
        code,
    }
}

pub fn format_checkpoints(records: &[tipple_tools::CheckpointRecord]) -> String {
    if records.is_empty() {
        return "no checkpoints\n".to_string();
    }
    let mut out = String::new();
    for record in records {
        out.push_str(&format!(
            "#{}  {}  {}  {}  ({})\n",
            record.id,
            format_timestamp(record.timestamp),
            record.tool,
            record.path,
            if record.existed {
                "restores original"
            } else {
                "removes created file"
            }
        ));
    }
    out
}

pub fn format_undo(records: &[tipple_tools::CheckpointRecord]) -> String {
    if records.is_empty() {
        return "nothing reverted\n".to_string();
    }
    let mut out = String::new();
    for record in records {
        if record.existed {
            out.push_str(&format!("restored {} (#{})\n", record.path, record.id));
        } else {
            out.push_str(&format!("removed {} (#{})\n", record.path, record.id));
        }
    }
    out
}

async fn bisect_command(args: BisectArgs) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let options = tipple_tools::bisect::BisectOptions {
        test: args.test.clone(),
        good: args.good.clone(),
        bad: args.bad.clone(),
        max_steps: args.max_steps.unwrap_or(20),
        timeout_ms: args.timeout_ms.unwrap_or(120_000),
    };
    match tipple_tools::bisect::run_bisect(&cwd, &options).await {
        Ok(result) => {
            if args.json {
                return Output::ok(format!(
                    "{}\n",
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string())
                ));
            }
            let mut out = String::new();
            for step in result["steps"].as_array().cloned().unwrap_or_default() {
                out.push_str(&format!(
                    "  {} {} {}\n",
                    step["sha"].as_str().unwrap_or(""),
                    if step["passed"].as_bool() == Some(true) {
                        "pass"
                    } else {
                        "fail"
                    },
                    step["subject"].as_str().unwrap_or("")
                ));
            }
            if result["found"].as_bool() == Some(true) {
                out.push_str(&format!(
                    "culprit {} {}\n",
                    result["culprit"]["short"].as_str().unwrap_or(""),
                    result["culprit"]["subject"].as_str().unwrap_or("")
                ));
                out.push_str(&format!(
                    "by {} on {}\n",
                    result["culprit"]["author"].as_str().unwrap_or(""),
                    result["culprit"]["date"].as_str().unwrap_or("")
                ));
                out.push_str(&format!(
                    "revert: {}\n",
                    result["revert_hint"].as_str().unwrap_or("")
                ));
                if let Some(diff) = result["diff"].as_str() {
                    if !diff.trim().is_empty() {
                        out.push('\n');
                        out.push_str(diff);
                    }
                }
                Output::ok(out)
            } else {
                out.push_str(&format!(
                    "no culprit found after {} attempt(s)\n",
                    result["attempts"].as_u64().unwrap_or(0)
                ));
                Output {
                    stdout: out,
                    stderr: String::new(),
                    code: 1,
                }
            }
        }
        Err(err) => Output::error(format!("tipple bisect: {err}")),
    }
}

fn snapshot_command(args: SnapshotArgs) -> Output {
    let store = tipple_tools::SnapshotStore::default_state();
    let config = load_config().unwrap_or_default();
    let limits = tipple_tools::SnapshotLimits {
        max_files: config.tools.snapshot.max_files,
        max_bytes: config.tools.snapshot.max_bytes,
    };
    let workspace = |cwd: Option<String>| -> PathBuf {
        cwd.map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    };
    match args.action.unwrap_or(SnapshotAction::List) {
        SnapshotAction::List => {
            let snapshots = store.list();
            if snapshots.is_empty() {
                return Output::ok("no snapshots\n".to_string());
            }
            let lines: Vec<String> = snapshots
                .iter()
                .map(|meta| {
                    format!(
                        "{}  {}  {} files  {} bytes  {}{}",
                        meta.id,
                        meta.label,
                        meta.file_count,
                        meta.total_bytes,
                        meta.workspace,
                        if meta.truncated { "  [truncated]" } else { "" }
                    )
                })
                .collect();
            Output::ok(format!("{}\n", lines.join("\n")))
        }
        SnapshotAction::Create { label, cwd } => {
            match store.create(&workspace(cwd), &label, None, &limits) {
                Ok(meta) => Output::ok(format!(
                    "snapshot {} created ({} files, {} bytes)\n",
                    meta.id, meta.file_count, meta.total_bytes
                )),
                Err(err) => Output::error(format!("tipple snapshot: {err}")),
            }
        }
        SnapshotAction::Restore { id, cwd } => match store.restore(&id, &workspace(cwd)) {
            Ok(report) => Output::ok(format!(
                "restored snapshot {}: {} file(s) restored, {} file(s) removed\n",
                report.id,
                report.restored.len(),
                report.removed.len()
            )),
            Err(err) => Output::error(format!("tipple snapshot: {err}")),
        },
        SnapshotAction::Delete { id } => match store.delete(&id) {
            Ok(()) => Output::ok(format!("deleted snapshot {id}\n")),
            Err(err) => Output::error(format!("tipple snapshot: {err}")),
        },
    }
}

async fn preview_command(args: PreviewArgs) -> Output {
    let registry = tipple_tools::preview::PreviewRegistry::from_env();
    let config = load_config()
        .map(|config| config.tools.preview)
        .unwrap_or_default();
    match args.action.unwrap_or(PreviewAction::List) {
        PreviewAction::List => match registry.list() {
            Ok(records) => Output::ok(format!("{}\n", format_preview_list(&records))),
            Err(err) => Output::error(format!("tipple preview: {err}")),
        },
        PreviewAction::Start {
            command,
            port,
            name,
            cwd,
            timeout,
        } => {
            let cwd = cwd
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            let timeout = timeout.clamp(1, 120);
            match registry
                .start(
                    &command,
                    &cwd,
                    port,
                    name.as_deref(),
                    &config.host,
                    std::time::Duration::from_secs(timeout),
                )
                .await
            {
                Ok(record) => Output::ok(format!("{}\n", format_preview_record(&record))),
                Err(err) => Output::error(format!("tipple preview: {err}")),
            }
        }
        PreviewAction::Stop { id } => match registry.stop(&id) {
            Ok(record) => Output::ok(format!(
                "stopped preview {}\n{}\n",
                record.id,
                format_preview_record(&record)
            )),
            Err(err) => Output::error(format!("tipple preview: {err}")),
        },
        PreviewAction::Output { id, lines } => match registry.output(&id, lines) {
            Ok((record, output)) => Output::ok(format!(
                "{}\noutput:\n{}\n",
                format_preview_record(&record),
                if output.is_empty() {
                    "(empty)".to_string()
                } else {
                    output
                }
            )),
            Err(err) => Output::error(format!("tipple preview: {err}")),
        },
    }
}

pub fn format_preview_record(record: &tipple_tools::preview::PreviewRecord) -> String {
    format!(
        "Preview: {}\nid: {}\nname: {}\nstatus: {}\nport: {}\ncommand: {}\ncwd: {}\njob: {}",
        record.url,
        record.id,
        record.name,
        record.status,
        record.port,
        record.command,
        record.cwd,
        record.job_id
    )
}

pub fn format_preview_list(records: &[tipple_tools::preview::PreviewRecord]) -> String {
    if records.is_empty() {
        return "no previews".to_string();
    }
    records
        .iter()
        .map(|record| {
            format!(
                "{}  {}  {}  {}  port={}  {}",
                record.id, record.status, record.name, record.url, record.port, record.command
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn undo_command(args: UndoArgs) -> Output {
    let store = tipple_session::SessionStore::default_store();
    let session_id = match &args.session {
        Some(id) => id.clone(),
        None => match store.list() {
            Ok(summaries) => match summaries.first() {
                Some(summary) => summary.id.clone(),
                None => return Output::ok("no sessions found\n".to_string()),
            },
            Err(err) => return Output::error(format!("tipple undo: {err}")),
        },
    };
    let checkpoints = tipple_tools::CheckpointStore::default_state();
    let records = match checkpoints.list_checkpoints(&session_id) {
        Ok(records) => records,
        Err(err) => return Output::error(format!("tipple undo: {err}")),
    };
    if args.list {
        return Output::ok(format_checkpoints(&records));
    }
    if records.is_empty() {
        return Output::ok("no checkpoints to undo\n".to_string());
    }
    let count = if args.all { records.len() } else { 1 };
    match checkpoints.undo_last(&session_id, count) {
        Ok(reverted) => Output::ok(format_undo(&reverted)),
        Err(err) => Output::error(format!("tipple undo: {err}")),
    }
}

fn policy_command(args: PolicyCheckArgs) -> Output {
    let config = load_config().unwrap_or_default();
    match args.action {
        PolicyCheckAction::Explain { command, cwd, json } => {
            let workspace = policy_workspace(cwd);
            let effective = match policy_effective(&config, &workspace) {
                Ok(effective) => effective,
                Err(err) => return Output::error(format!("tipple policy: {err}")),
            };
            let rules = match tipple_sandbox::PolicyRuleSet::from_config(&effective.policy.rules) {
                Ok(rules) => rules,
                Err(err) => return Output::error(format!("tipple policy: {err}")),
            };
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let mut evaluation = rules.evaluate_with_home(
                tipple_sandbox::PolicyAction::Exec,
                &command,
                &workspace,
                home.as_deref(),
            );
            if evaluation.decision.is_none() && effective.policy.shell_allowlist_mode {
                let allowlist =
                    tipple_sandbox::ShellAllowlist::new(true, &effective.policy.shell_allowlist);
                evaluation = allowlist.evaluate(&command);
            }
            let decision = evaluation
                .decision
                .map(|decision| decision.label())
                .unwrap_or("ask");
            if json {
                let body = serde_json::json!({
                    "action": evaluation.action.label(),
                    "target": evaluation.target,
                    "decision": decision,
                    "rule": evaluation.rule.as_ref().map(|rule| rule.label()),
                    "pattern": evaluation.rule.as_ref().map(|rule| rule.pattern.clone()),
                    "reason": evaluation.rule.as_ref().and_then(|rule| rule.reason.clone()),
                    "matching": evaluation.matching,
                    "allowlist_mode": effective.policy.shell_allowlist_mode,
                    "explanation": evaluation.explanation,
                });
                return Output::ok(format!("{body}\n"));
            }
            let mut out = format!("decision: {decision}\n");
            match &evaluation.rule {
                Some(rule) => {
                    out.push_str(&format!(
                        "rule: {} ({} {})\n",
                        rule.label(),
                        rule.action.label(),
                        rule.pattern
                    ));
                    if let Some(reason) = &rule.reason {
                        out.push_str(&format!("reason: {reason}\n"));
                    }
                }
                None => out.push_str("rule: no rule or allowlist entry matched\n"),
            }
            out.push_str(&format!("target: {}\n", evaluation.target));
            out.push_str(&format!("{}\n", evaluation.explanation));
            Output::ok(out)
        }
        PolicyCheckAction::Simulate { command, cwd, json } => {
            let workspace = policy_workspace(cwd);
            let effective = match policy_effective(&config, &workspace) {
                Ok(effective) => effective,
                Err(err) => return Output::error(format!("tipple policy: {err}")),
            };
            let rules = match tipple_sandbox::PolicyRuleSet::from_config(&effective.policy.rules) {
                Ok(rules) => rules,
                Err(err) => return Output::error(format!("tipple policy: {err}")),
            };
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let mut evaluation = rules.evaluate_with_home(
                tipple_sandbox::PolicyAction::Exec,
                &command,
                &workspace,
                home.as_deref(),
            );
            let mut source = "rule";
            if evaluation.decision.is_none() && effective.policy.shell_allowlist_mode {
                let allowlist =
                    tipple_sandbox::ShellAllowlist::new(true, &effective.policy.shell_allowlist);
                let allowlist_evaluation = allowlist.evaluate(&command);
                if allowlist_evaluation.decision.is_some() {
                    evaluation = allowlist_evaluation;
                    source = "allowlist";
                }
            }
            let (decision, fallback) = match evaluation.decision {
                Some(decision) => (decision.label().to_string(), None),
                None => {
                    let permission = config
                        .tools
                        .permissions
                        .get("shell")
                        .copied()
                        .unwrap_or(config.tools.default);
                    source = "default";
                    (
                        match permission {
                            tipple_config::Permission::Allow => "allow",
                            tipple_config::Permission::Ask => "ask",
                            tipple_config::Permission::Deny => "deny",
                        }
                        .to_string(),
                        Some(permission),
                    )
                }
            };
            if json {
                let body = serde_json::json!({
                    "action": evaluation.action.label(),
                    "target": evaluation.target,
                    "decision": decision,
                    "source": source,
                    "rule": evaluation.rule.as_ref().map(|rule| rule.label()),
                    "pattern": evaluation.rule.as_ref().map(|rule| rule.pattern.clone()),
                    "reason": evaluation.rule.as_ref().and_then(|rule| rule.reason.clone()),
                    "matching": evaluation.matching,
                    "allowlist_mode": effective.policy.shell_allowlist_mode,
                    "explanation": evaluation.explanation,
                });
                return Output::ok(format!("{body}\n"));
            }
            let mut out = format!("decision: {decision}\nsource: {source}\n");
            match &evaluation.rule {
                Some(rule) => {
                    out.push_str(&format!(
                        "rule: {} ({} {})\n",
                        rule.label(),
                        rule.action.label(),
                        rule.pattern
                    ));
                    if let Some(reason) = &rule.reason {
                        out.push_str(&format!("reason: {reason}\n"));
                    }
                }
                None if fallback.is_some() => {
                    out.push_str("rule: no rule or allowlist entry matched\n")
                }
                None => {}
            }
            out.push_str(&format!("target: {}\n", evaluation.target));
            if fallback.is_none() {
                out.push_str(&format!("{}\n", evaluation.explanation));
            } else {
                out.push_str(&format!(
                    "shell falls back to the configured default permission ({})\n",
                    evaluation.explanation
                ));
            }
            Output::ok(out)
        }
        PolicyCheckAction::Layers { cwd, json } => {
            let workspace = policy_workspace(cwd);
            policy_layers_report(&config, &workspace, json)
        }
        PolicyCheckAction::Diff { cwd, json } => {
            let workspace = policy_workspace(cwd);
            policy_diff_report(&config, &workspace, json)
        }
        PolicyCheckAction::SetPreset { preset, cwd, json } => {
            let workspace = policy_workspace(cwd);
            policy_set_preset(&config, &workspace, &preset, json)
        }
        PolicyCheckAction::Check {
            action,
            target,
            cwd,
            json,
        } => {
            let workspace = policy_workspace(cwd);
            let effective = match policy_effective(&config, &workspace) {
                Ok(effective) => effective,
                Err(err) => return Output::error(format!("tipple policy: {err}")),
            };
            let rules = match tipple_sandbox::PolicyRuleSet::from_config(&effective.policy.rules) {
                Ok(rules) => rules,
                Err(err) => return Output::error(format!("tipple policy: {err}")),
            };
            let Some(parsed) = tipple_sandbox::PolicyAction::parse(&action) else {
                return Output::error(format!(
                    "tipple policy: unknown action `{action}` (use read, write, exec, or net)"
                ));
            };
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let mut evaluation =
                rules.evaluate_with_home(parsed, &target, &workspace, home.as_deref());
            if parsed == tipple_sandbox::PolicyAction::Exec
                && evaluation.decision.is_none()
                && effective.policy.shell_allowlist_mode
            {
                let allowlist =
                    tipple_sandbox::ShellAllowlist::new(true, &effective.policy.shell_allowlist);
                evaluation = allowlist.evaluate(&target);
            }
            if json {
                let body = serde_json::json!({
                    "action": evaluation.action.label(),
                    "target": evaluation.target,
                    "decision": evaluation.decision.map(|decision| decision.label()),
                    "rule": evaluation.rule.as_ref().map(|rule| rule.label()),
                    "pattern": evaluation.rule.as_ref().map(|rule| rule.pattern.clone()),
                    "reason": evaluation.rule.as_ref().and_then(|rule| rule.reason.clone()),
                    "matching": evaluation.matching,
                    "explanation": evaluation.explanation,
                });
                return Output::ok(format!("{body}\n"));
            }
            let mut out = format!(
                "decision: {}\n",
                evaluation
                    .decision
                    .map(|decision| decision.label())
                    .unwrap_or("no rule matched")
            );
            if let Some(rule) = &evaluation.rule {
                out.push_str(&format!(
                    "rule: {} ({} {})\n",
                    rule.label(),
                    rule.action.label(),
                    rule.pattern
                ));
                if let Some(reason) = &rule.reason {
                    out.push_str(&format!("reason: {reason}\n"));
                }
            }
            out.push_str(&format!("target: {}\n", evaluation.target));
            out.push_str(&format!("{}\n", evaluation.explanation));
            Output::ok(out)
        }
    }
}

fn policy_set_preset(config: &Config, workspace: &Path, requested: &str, json: bool) -> Output {
    let Some(preset) = tipple_config::PolicyPreset::parse(requested) else {
        return Output::error(format!(
            "tipple policy: unknown preset `{requested}`: use strict, balanced, or yolo"
        ));
    };
    let effective = match policy_effective(config, workspace) {
        Ok(effective) => effective,
        Err(err) => return Output::error(format!("tipple policy: {err}")),
    };
    let mut after = config.clone();
    after.policy.preset = preset;
    let policy = after.policy.clone();
    policy.apply(&mut after);
    let mut changes: Vec<serde_json::Value> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    if effective.policy.preset != after.policy.preset {
        lines.push(format!(
            "preset: {} -> {}",
            effective.policy.preset.label(),
            after.policy.preset.label()
        ));
        changes.push(serde_json::json!({
            "field": "preset",
            "was": effective.policy.preset.label(),
            "now": after.policy.preset.label(),
        }));
    }
    if config.tools.default != after.tools.default {
        lines.push(format!(
            "tools.default: {} -> {}",
            config.tools.default.label(),
            after.tools.default.label()
        ));
        changes.push(serde_json::json!({
            "field": "tools.default",
            "was": config.tools.default.label(),
            "now": after.tools.default.label(),
        }));
    }
    let mut tools: Vec<&String> = after.tools.permissions.keys().collect();
    tools.sort();
    for tool in tools {
        let before_value = config.tools.permissions.get(tool);
        let after_value = after.tools.permissions.get(tool);
        if before_value != after_value {
            let was = before_value.map(|value| value.label()).unwrap_or("unset");
            let now = after_value.map(|value| value.label()).unwrap_or("unset");
            lines.push(format!("tools.permissions.{tool}: {was} -> {now}"));
            changes.push(serde_json::json!({
                "field": format!("tools.permissions.{tool}"),
                "was": was,
                "now": now,
            }));
        }
    }
    if config.safeguard.mode != after.safeguard.mode {
        lines.push(format!(
            "safeguard.mode: {} -> {}",
            config.safeguard.mode, after.safeguard.mode
        ));
        changes.push(serde_json::json!({
            "field": "safeguard.mode",
            "was": config.safeguard.mode,
            "now": after.safeguard.mode,
        }));
    }
    if config.subagents.enabled != after.subagents.enabled {
        lines.push(format!(
            "subagents.enabled: {} -> {}",
            config.subagents.enabled, after.subagents.enabled
        ));
        changes.push(serde_json::json!({
            "field": "subagents.enabled",
            "was": config.subagents.enabled,
            "now": after.subagents.enabled,
        }));
    }
    if config.auto_pr.enabled != after.auto_pr.enabled {
        lines.push(format!(
            "auto_pr.enabled: {} -> {}",
            config.auto_pr.enabled, after.auto_pr.enabled
        ));
        changes.push(serde_json::json!({
            "field": "auto_pr.enabled",
            "was": config.auto_pr.enabled,
            "now": after.auto_pr.enabled,
        }));
    }
    let project_path = config_commands::project_policy_preset_path(workspace);
    let target = match &project_path {
        Some(path) => path.clone(),
        None => tipple_config::paths().config_file,
    };
    let written = match &project_path {
        Some(path) => config_commands::set_project_policy_preset(path, preset.label()),
        None => {
            config_commands::update_user_config(&target, "policy.preset", preset.label(), &[], &[])
                .map(|_| ())
        }
    };
    if let Err(err) = written {
        return Output::error(format!("tipple policy: {err}"));
    }
    if json {
        let body = serde_json::json!({
            "preset": preset.label(),
            "target": target.display().to_string(),
            "layer": if project_path.is_some() { "project" } else { "user" },
            "changes": changes,
        });
        return Output::ok(format!("{body}\n"));
    }
    let mut out = String::new();
    for line in &lines {
        out.push_str(line);
        out.push('\n');
    }
    if lines.is_empty() {
        out.push_str(&format!("preset: {} (no changes)\n", preset.label()));
    }
    out.push_str(&format!("wrote {}\n", target.display()));
    Output::ok(out)
}

fn policy_workspace(cwd: Option<String>) -> PathBuf {
    cwd.map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn policy_effective(
    config: &Config,
    workspace: &Path,
) -> Result<tipple_config::EffectivePolicy, String> {
    let paths = tipple_config::paths();
    let layers = tipple_config::load_layers(&paths.config_dir, workspace)?;
    Ok(tipple_config::effective_policy(&layers, &config.policy))
}

fn policy_layers_report(config: &Config, workspace: &Path, json: bool) -> Output {
    let paths = tipple_config::paths();
    let layers = match tipple_config::load_layers(&paths.config_dir, workspace) {
        Ok(layers) => layers,
        Err(err) => return Output::error(format!("tipple policy: {err}")),
    };
    let effective = tipple_config::effective_policy(&layers, &config.policy);
    if json {
        let mut layer_rows: Vec<serde_json::Value> = layers
            .iter()
            .map(|layer| {
                serde_json::json!({
                    "source": layer.source.label(),
                    "origin": layer.origin,
                    "rules": layer.overlay.rules.len(),
                })
            })
            .collect();
        layer_rows.push(serde_json::json!({
            "source": "user",
            "origin": paths.config_file.display().to_string(),
            "rules": config.policy.rules.len(),
        }));
        let rules: Vec<serde_json::Value> = effective
            .rules
            .iter()
            .map(|entry| {
                serde_json::json!({
                    "source": entry.source.label(),
                    "origin": entry.origin,
                    "name": entry.rule.name,
                    "action": entry.rule.action,
                    "pattern": entry.rule.pattern,
                    "decision": entry.rule.decision,
                })
            })
            .collect();
        let body = serde_json::json!({
            "layers": layer_rows,
            "preset": effective.policy.preset.label(),
            "shell_allowlist_mode": effective.policy.shell_allowlist_mode,
            "shell_allowlist": effective.policy.shell_allowlist,
            "rules": rules,
        });
        return Output::ok(format!("{body}\n"));
    }
    let mut out = String::new();
    for layer in &layers {
        out.push_str(&format!(
            "{}: {} ({} rules)\n",
            layer.source.label(),
            layer.origin,
            layer.overlay.rules.len()
        ));
    }
    out.push_str(&format!(
        "user: {} ({} rules)\n",
        paths.config_file.display(),
        config.policy.rules.len()
    ));
    out.push_str(&format!(
        "preset: {}\nshell_allowlist_mode: {}\neffective rules: {}\n",
        effective.policy.preset.label(),
        effective.policy.shell_allowlist_mode,
        effective.policy.rules.len()
    ));
    for entry in &effective.rules {
        out.push_str(&format!(
            "  {:<5} {:<5} {:<28} {:<18} [{}]\n",
            entry.rule.decision,
            entry.rule.action,
            entry.rule.pattern,
            entry.rule.name.clone().unwrap_or_else(|| "-".to_string()),
            entry.source.label()
        ));
    }
    Output::ok(out)
}

fn policy_diff_report(config: &Config, workspace: &Path, json: bool) -> Output {
    let layers = match tipple_config::load_layers(&tipple_config::paths().config_dir, workspace) {
        Ok(layers) => layers,
        Err(err) => return Output::error(format!("tipple policy: {err}")),
    };
    let effective = tipple_config::effective_policy(&layers, &config.policy);
    let mut layer_rules: std::collections::BTreeMap<
        String,
        (tipple_config::PolicySource, tipple_config::PolicyRuleConfig),
    > = std::collections::BTreeMap::new();
    for layer in &layers {
        for rule in &layer.overlay.rules {
            layer_rules.insert(tipple_config::rule_key(rule), (layer.source, rule.clone()));
        }
    }
    let mut lines: Vec<String> = Vec::new();
    let mut changes: Vec<serde_json::Value> = Vec::new();
    for entry in &effective.rules {
        let key = tipple_config::rule_key(&entry.rule);
        match layer_rules.get(&key) {
            Some((weaker_source, weaker)) if entry.source == tipple_config::PolicySource::User => {
                if weaker.decision != entry.rule.decision {
                    lines.push(format!(
                        "override {key}: {} -> {} [user, was {}]",
                        weaker.decision,
                        entry.rule.decision,
                        weaker_source.label()
                    ));
                    changes.push(serde_json::json!({
                        "kind": "override",
                        "key": key,
                        "layer": "user",
                        "was": weaker.decision,
                        "now": entry.rule.decision,
                        "replaced": weaker_source.label(),
                    }));
                }
            }
            Some(_) => {}
            None => {
                lines.push(format!(
                    "add {key}: {} {} [{}, {}]",
                    entry.rule.action,
                    entry.rule.decision,
                    entry.source.label(),
                    entry.origin
                ));
                changes.push(serde_json::json!({
                    "kind": "add",
                    "key": key,
                    "layer": entry.source.label(),
                    "decision": entry.rule.decision,
                }));
            }
        }
    }
    if effective.policy.preset != config.policy.preset {
        lines.push(format!(
            "preset: {} -> {}",
            config.policy.preset.label(),
            effective.policy.preset.label()
        ));
        changes.push(serde_json::json!({
            "kind": "preset",
            "was": config.policy.preset.label(),
            "now": effective.policy.preset.label(),
        }));
    }
    if effective.policy.shell_allowlist_mode != config.policy.shell_allowlist_mode {
        lines.push(format!(
            "shell_allowlist_mode: {} -> {}",
            config.policy.shell_allowlist_mode, effective.policy.shell_allowlist_mode
        ));
        changes.push(serde_json::json!({
            "kind": "shell_allowlist_mode",
            "was": config.policy.shell_allowlist_mode,
            "now": effective.policy.shell_allowlist_mode,
        }));
    }
    if effective.policy.shell_allowlist != config.policy.shell_allowlist {
        lines.push(format!(
            "shell_allowlist: {:?} -> {:?}",
            config.policy.shell_allowlist, effective.policy.shell_allowlist
        ));
        changes.push(serde_json::json!({
            "kind": "shell_allowlist",
            "was": config.policy.shell_allowlist,
            "now": effective.policy.shell_allowlist,
        }));
    }
    if json {
        let body = serde_json::json!({
            "layers": layers.iter().map(|layer| layer.source.label()).collect::<Vec<_>>(),
            "changes": changes,
            "unchanged": changes.is_empty(),
        });
        return Output::ok(format!("{body}\n"));
    }
    if lines.is_empty() {
        return Output::ok(
            "no changes: the user policy already matches the layered policy\n".to_string(),
        );
    }
    let mut out = String::new();
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    Output::ok(out)
}

fn format_undo_tree_turns(snapshots: &[tipple_tools::TurnSnapshot]) -> String {
    if snapshots.is_empty() {
        return "no turns captured for this session\n".to_string();
    }
    let mut out = String::new();
    for snapshot in snapshots {
        out.push_str(&format!(
            "{:>3}  {}  {:>4} files  {}\n",
            snapshot.turn,
            format_timestamp(snapshot.timestamp),
            snapshot.files.len(),
            snapshot.label
        ));
    }
    out
}

fn format_undo_tree_changes(changes: &[tipple_tools::FileChange]) -> String {
    if changes.is_empty() {
        return "no file changes in this turn\n".to_string();
    }
    let mut out = String::new();
    for change in changes {
        out.push_str(&format!(
            "{}  {}  ({} -> {} bytes)\n",
            change.status.label(),
            change.path,
            change.before_size,
            change.after_size
        ));
    }
    out
}

fn format_undo_tree_restore(report: &tipple_tools::TurnRestoreReport) -> String {
    if report.has_conflicts() {
        let mut out = format!(
            "cannot restore turn {}: {} file(s) would be overwritten\n",
            report.turn,
            report.conflicts.len()
        );
        for conflict in &report.conflicts {
            out.push_str(&format!("  {}: {}\n", conflict.path, conflict.reason));
        }
        out.push_str("re-run with --force to overwrite, or restore a single file with --path\n");
        return out;
    }
    if !report.applied {
        return format!(
            "workspace already matches turn {} ({} file(s) unchanged)\n",
            report.turn, report.unchanged
        );
    }
    let mut out = format!("restored turn {}\n", report.turn);
    for path in &report.restored {
        out.push_str(&format!("  restored {path}\n"));
    }
    for path in &report.removed {
        out.push_str(&format!("  removed {path}\n"));
    }
    if let Some(snapshot) = report.snapshot {
        out.push_str(&format!("recorded as turn {snapshot}\n"));
    }
    out
}

fn undo_tree_command(args: UndoTreeArgs) -> Output {
    let sessions = tipple_session::SessionStore::default_store();
    let session_id = match &args.session {
        Some(id) => id.clone(),
        None => match sessions.list() {
            Ok(summaries) => summaries
                .first()
                .map(|summary| summary.id.clone())
                .unwrap_or_else(|| "default".to_string()),
            Err(err) => return Output::error(format!("tipple undo-tree: {err}")),
        },
    };
    let tree = tipple_tools::UndoTree::default_state();
    match args.action.unwrap_or(UndoTreeAction::List { json: false }) {
        UndoTreeAction::List { json } => {
            let snapshots = match tree.list(&session_id) {
                Ok(snapshots) => snapshots,
                Err(err) => return Output::error(format!("tipple undo-tree: {err}")),
            };
            if json {
                let body = match serde_json::to_string_pretty(&snapshots) {
                    Ok(body) => body,
                    Err(err) => return Output::error(format!("tipple undo-tree: {err}")),
                };
                return Output::ok(format!("{body}\n"));
            }
            Output::ok(format_undo_tree_turns(&snapshots))
        }
        UndoTreeAction::Capture { label, cwd } => {
            let workspace = cwd
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            match tree.capture(&session_id, &workspace, &label) {
                Ok(snapshot) => Output::ok(format!(
                    "captured turn {} ({} files)\n",
                    snapshot.turn,
                    snapshot.files.len()
                )),
                Err(err) => Output::error(format!("tipple undo-tree: {err}")),
            }
        }
        UndoTreeAction::Diff { turn, path, json } => {
            if let Some(path) = path {
                return match tree.file_diff(&session_id, turn, &path) {
                    Ok(diff) if json => Output::ok(format!(
                        "{}\n",
                        serde_json::json!({ "turn": turn, "path": path, "diff": diff })
                    )),
                    Ok(diff) => Output::ok(diff),
                    Err(err) => Output::error(format!("tipple undo-tree: {err}")),
                };
            }
            let changes = match tree.changes(&session_id, turn) {
                Ok(changes) => changes,
                Err(err) => return Output::error(format!("tipple undo-tree: {err}")),
            };
            if json {
                let rows: Vec<serde_json::Value> = changes
                    .iter()
                    .map(|change| {
                        serde_json::json!({
                            "path": change.path,
                            "status": change.status.label(),
                            "before_size": change.before_size,
                            "after_size": change.after_size,
                        })
                    })
                    .collect();
                return Output::ok(format!("{}\n", serde_json::Value::Array(rows)));
            }
            Output::ok(format_undo_tree_changes(&changes))
        }
        UndoTreeAction::Restore {
            turn,
            path,
            force,
            cwd,
            json,
        } => {
            let workspace = cwd
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            let report = match tree.restore(&session_id, &workspace, turn, path.as_deref(), force) {
                Ok(report) => report,
                Err(err) => return Output::error(format!("tipple undo-tree: {err}")),
            };
            if json {
                let body = serde_json::json!({
                    "turn": report.turn,
                    "applied": report.applied,
                    "restored": report.restored,
                    "removed": report.removed,
                    "unchanged": report.unchanged,
                    "conflicts": report
                        .conflicts
                        .iter()
                        .map(|conflict| serde_json::json!({ "path": conflict.path, "reason": conflict.reason }))
                        .collect::<Vec<_>>(),
                    "snapshot": report.snapshot,
                });
                let text = format_undo_tree_restore(&report);
                if report.has_conflicts() {
                    return Output {
                        stdout: format!("{body}\n"),
                        stderr: text,
                        code: 1,
                    };
                }
                return Output::ok(format!("{body}\n"));
            }
            let text = format_undo_tree_restore(&report);
            if report.has_conflicts() {
                return Output::error(text.trim_end().to_string());
            }
            Output::ok(text)
        }
    }
}

fn format_turns(turns: &[tipple_session::SessionTurn]) -> String {
    if turns.is_empty() {
        return "no turns in this session\n".to_string();
    }
    let mut out = String::new();
    for turn in turns {
        out.push_str(&format!(
            "{:>3}  {}  {:>3} msgs  {}\n",
            turn.index,
            format_timestamp(turn.ts),
            turn.messages,
            turn.preview
        ));
    }
    out
}

fn rewind_command(args: RewindArgs) -> Output {
    let store = tipple_session::SessionStore::default_store();
    let session_id = match &args.session {
        Some(id) => id.clone(),
        None => match store.list() {
            Ok(summaries) => match summaries.first() {
                Some(summary) => summary.id.clone(),
                None => return Output::ok("no sessions found\n".to_string()),
            },
            Err(err) => return Output::error(format!("tipple rewind: {err}")),
        },
    };
    let session = match store.open(&session_id) {
        Ok(session) => session,
        Err(err) => return Output::error(format!("tipple rewind: {err}")),
    };
    let turns = match session.turns() {
        Ok(turns) => turns,
        Err(err) => return Output::error(format!("tipple rewind: {err}")),
    };
    let Some(target) = args.turn else {
        return Output::ok(format_turns(&turns));
    };
    if args.list {
        return Output::ok(format_turns(&turns));
    }
    let outcome = match session.rewind_to_turn(target) {
        Ok(outcome) => outcome,
        Err(err) => return Output::error(format!("tipple rewind: {err}")),
    };
    if outcome.removed_messages == 0 {
        return Output::ok(format!(
            "session {session_id} has nothing after turn {target}: {} turn(s) kept\n",
            outcome.kept_turns
        ));
    }
    let mut reverted = Vec::new();
    if !args.no_files {
        if let Some(cutoff) = outcome.cutoff_ts {
            let checkpoints = tipple_tools::CheckpointStore::default_state();
            match checkpoints.revert_after(&session_id, cutoff) {
                Ok(records) => reverted = records,
                Err(err) => return Output::error(format!("tipple rewind: {err}")),
            }
        }
    }
    let mut out = format!(
        "rewound session {session_id} to turn {}: removed {} message(s) from {} turn(s), reverted {} file checkpoint(s)\n",
        outcome.kept_turns,
        outcome.removed_messages,
        outcome.removed_turns,
        reverted.len()
    );
    for record in &reverted {
        if record.existed {
            out.push_str(&format!("  restored {} (#{})\n", record.path, record.id));
        } else {
            out.push_str(&format!("  removed {} (#{})\n", record.path, record.id));
        }
    }
    Output::ok(out)
}

fn format_messages(messages: &[tipple_session::SessionMessage]) -> String {
    if messages.is_empty() {
        return "no messages in this session\n".to_string();
    }
    let mut out = String::new();
    for message in messages {
        out.push_str(&format!(
            "{:>3}  {}  {:<9}  {}\n",
            message.index,
            format_timestamp(message.ts),
            role_label(message.role),
            message.preview
        ));
    }
    out
}

fn role_label(role: tipple_provider::Role) -> &'static str {
    match role {
        tipple_provider::Role::System => "system",
        tipple_provider::Role::User => "user",
        tipple_provider::Role::Assistant => "assistant",
        tipple_provider::Role::Tool => "tool",
    }
}

fn revert_command(args: RevertArgs) -> Output {
    let store = tipple_session::SessionStore::default_store();
    let session_id = match &args.session {
        Some(id) => id.clone(),
        None => match store.list() {
            Ok(summaries) => match summaries.first() {
                Some(summary) => summary.id.clone(),
                None => return Output::ok("no sessions found\n".to_string()),
            },
            Err(err) => return Output::error(format!("tipple revert: {err}")),
        },
    };
    let session = match store.open(&session_id) {
        Ok(session) => session,
        Err(err) => return Output::error(format!("tipple revert: {err}")),
    };
    let messages = match session.messages() {
        Ok(messages) => messages,
        Err(err) => return Output::error(format!("tipple revert: {err}")),
    };
    let Some(target) = args.message else {
        return Output::ok(format_messages(&messages));
    };
    if args.list {
        return Output::ok(format_messages(&messages));
    }
    let outcome = match session.revert_to_message(target) {
        Ok(outcome) => outcome,
        Err(err) => return Output::error(format!("tipple revert: {err}")),
    };
    if outcome.removed_messages == 0 {
        return Output::ok(format!(
            "session {session_id} has nothing after message {target}: {} message(s) kept\n",
            outcome.kept_messages
        ));
    }
    let mut reverted = Vec::new();
    if !args.no_files {
        if let Some(cutoff) = outcome.cutoff_ts {
            let checkpoints = tipple_tools::CheckpointStore::default_state();
            match checkpoints.revert_after(&session_id, cutoff) {
                Ok(records) => reverted = records,
                Err(err) => return Output::error(format!("tipple revert: {err}")),
            }
        }
    }
    let mut out = format!(
        "reverted session {session_id} to message {}: kept {} message(s), removed {} message(s), reverted {} file checkpoint(s)\n",
        target,
        outcome.kept_messages,
        outcome.removed_messages,
        reverted.len()
    );
    for record in &reverted {
        if record.existed {
            out.push_str(&format!("  restored {} (#{})\n", record.path, record.id));
        } else {
            out.push_str(&format!("  removed {} (#{})\n", record.path, record.id));
        }
    }
    Output::ok(out)
}

pub fn format_skills(skills: &[tipple_config::SkillDefinition], project_dir: &Path) -> String {
    if skills.is_empty() {
        return "no skills loaded\n".to_string();
    }
    let mut out = String::new();
    for skill in skills {
        let source = if skill.source.starts_with(project_dir) {
            "project"
        } else {
            "user"
        };
        out.push_str(&format!(
            "{}  {}  {}  [{}]\n",
            skill.name,
            skill.description,
            skill.source.display(),
            source
        ));
    }
    out
}

pub fn format_themes(catalog: &tipple_tui::theme::ThemeCatalog, active: &str) -> String {
    let width = catalog
        .themes()
        .iter()
        .map(|theme| theme.name.len())
        .max()
        .unwrap_or(4);
    let mut out = String::new();
    for (theme, source, path) in catalog.entries() {
        let marker = if theme.name.eq_ignore_ascii_case(active) {
            "*"
        } else {
            " "
        };
        let name = format!("{marker} {:width$}", theme.name);
        match path {
            Some(path) => out.push_str(&format!(
                "{name}  {:<8}  {}\n",
                source.label(),
                path.display()
            )),
            None => out.push_str(&format!("{name}  {}\n", source.label())),
        }
    }
    out
}

async fn serve_command(args: ServeArgs, agent: Option<String>, demo: bool) -> Output {
    let mut config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let selection = match resolve_agent(&cwd, agent.as_deref()) {
        Ok(selection) => selection,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    if let Some(model) = args.model.clone() {
        config.general.default_model = Some(model);
    }
    if let Some(provider) = args.provider.clone() {
        config.general.default_provider = Some(provider);
    }
    if demo {
        config.general.default_provider = Some(tipple_tui::demo::DEMO_PROVIDER.to_string());
        config.general.default_model = Some(tipple_tui::demo::DEMO_MODEL.to_string());
    }
    let live_config = std::sync::Arc::new(std::sync::Mutex::new(config.clone()));
    let factory_config = live_config.clone();
    let provider_factory = std::sync::Arc::new(move |provider: &str, _model: &str| {
        if provider.eq_ignore_ascii_case(tipple_tui::demo::DEMO_PROVIDER) {
            Ok(std::sync::Arc::new(tipple_tui::demo::DemoProvider)
                as std::sync::Arc<dyn tipple_provider::Provider>)
        } else {
            let current = match factory_config.lock() {
                Ok(config) => config.clone(),
                Err(_) => Config::default(),
            };
            tipple_provider::ProviderRegistry::from_config(&current).resolve(provider)
        }
    });
    let reload_target = live_config.clone();
    let on_config_reload: std::sync::Arc<dyn Fn(&Config) + Send + Sync> =
        std::sync::Arc::new(move |config: &Config| {
            if let Ok(mut slot) = reload_target.lock() {
                *slot = config.clone();
            }
        });
    let options = tipple_server::ServeOptions {
        config,
        session_store: tipple_session::SessionStore::from_paths(&tipple_config::paths()),
        provider_factory,
        default_agent: Some(selection.name),
        jobs: tipple_jobs::JobRegistry::from_env(),
        live: Default::default(),
        on_config_reload: Some(on_config_reload),
        task_store: Some(tipple_config::paths().state_dir.join("headless-tasks.json")),
        token_store: Some(
            tipple_config::paths()
                .state_dir
                .join("workspace-tokens.json"),
        ),
    };
    if args.web {
        let token = args
            .token
            .clone()
            .unwrap_or_else(tipple_server::web::generate_token);
        if args.host != "127.0.0.1" && args.host != "localhost" && args.host != "::1" {
            eprintln!(
                "tipple: warning: --host {} exposes the web UI beyond localhost; anyone who obtains the token can run tools in this workspace",
                args.host
            );
        }
        let handle = match tipple_server::web::bind_web(&args.host, args.port, token, options).await
        {
            Ok(handle) => handle,
            Err(err) => return Output::error(format!("tipple: serve --web failed: {err}")),
        };
        eprintln!("Tipple Web UI: {}", handle.url());
        return match handle.task.await {
            Ok(Ok(())) => Output::ok(String::new()),
            Ok(Err(err)) => Output::error(format!("tipple: serve --web failed: {err}")),
            Err(err) => Output::error(format!("tipple: serve --web task failed: {err}")),
        };
    }
    match tipple_server::serve_with(tokio::io::stdin(), tokio::io::stdout(), options).await {
        Ok(()) => Output::ok(String::new()),
        Err(err) => Output::error(format!("tipple: serve failed: {err}")),
    }
}

pub fn man_command(args: ManArgs) -> Output {
    let root = Cli::command();
    if args.list {
        let names: Vec<String> = man::paths(&root)
            .into_iter()
            .map(|path| man::page_name(&path))
            .collect();
        return Output::ok(names.join("\n"));
    }
    if let Some(dir) = args.dir {
        return match man::write_pages(&root, &dir) {
            Ok(files) => Output::ok(
                files
                    .iter()
                    .map(|file| file.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            Err(err) => Output::error(format!(
                "tipple man: cannot write to {}: {err}",
                dir.display()
            )),
        };
    }
    match man::render_page(&root, &args.command) {
        Some(page) => Output::ok(page),
        None => Output::error(format!(
            "tipple man: unknown command: {} (run `tipple man --list` for available pages)",
            args.command.join(" ")
        )),
    }
}

pub fn format_keys(keymap: &tipple_tui::keymap::Keymap) -> String {
    let rows = keymap.rows();
    let name_width = rows.iter().map(|row| row.0.len()).max().unwrap_or(4).max(8);
    let chord_width = rows.iter().map(|row| row.1.len()).max().unwrap_or(5).max(8);
    let mut out = String::new();
    for (name, chord, description) in rows {
        out.push_str(&format!(
            "{name:<name_width$}  {chord:<chord_width$}  {description}\n"
        ));
    }
    out
}

fn keys_command(args: KeysArgs) -> Output {
    match args.action {
        None | Some(KeysAction::List) => {
            let config = match load_config() {
                Ok(config) => config,
                Err(output) => return output,
            };
            let keymap = tipple_tui::keymap::Keymap::from_config(&config.keys);
            let mut output = Output::ok(format_keys(&keymap));
            if !keymap.warnings.is_empty() {
                output.stderr = format!("{}\n", keymap.warnings.join("\n"));
            }
            output
        }
        Some(KeysAction::Set { action, chord }) => {
            let Some(spec) = tipple_tui::keymap::ACTIONS
                .iter()
                .find(|spec| spec.name == action.trim())
            else {
                let names: Vec<&str> = tipple_tui::keymap::ACTIONS
                    .iter()
                    .map(|spec| spec.name)
                    .collect();
                return Output::error(format!(
                    "tipple keys: unknown action: {action} (available: {})",
                    names.join(", ")
                ));
            };
            let parsed = match tipple_tui::keymap::Chord::parse(&chord) {
                Ok(parsed) => parsed,
                Err(err) => return Output::error(format!("tipple keys: {err}")),
            };
            let mut config = match load_config() {
                Ok(config) => config,
                Err(output) => return output,
            };
            let mut check = config.keys.clone();
            check.insert(action.trim().to_string(), chord.trim().to_string());
            let candidate = tipple_tui::keymap::Keymap::from_config(&check);
            if !candidate.warnings.is_empty() {
                let relevant: Vec<&String> = candidate
                    .warnings
                    .iter()
                    .filter(|warning| warning.contains(&action) || warning.contains("conflicts"))
                    .collect();
                if !relevant.is_empty() {
                    return Output::error(format!(
                        "tipple keys: {}",
                        relevant
                            .iter()
                            .map(|warning| warning.as_str())
                            .collect::<Vec<_>>()
                            .join("; ")
                    ));
                }
            }
            config
                .keys
                .insert(action.trim().to_string(), parsed.display());
            match tipple_config::save(&config) {
                Ok(()) => Output::ok(format!(
                    "{} = {} ({})",
                    spec.name,
                    parsed.display(),
                    spec.description
                )),
                Err(err) => Output::error(format!("tipple keys: {err}")),
            }
        }
        Some(KeysAction::Preset { name }) => {
            let requested = name.unwrap_or_else(|| "list".to_string());
            let requested = requested.trim().to_ascii_lowercase();
            if requested == "list" {
                let mut out = String::new();
                for preset in tipple_tui::keymap::PRESETS {
                    out.push_str(&format!("{:<8} {}\n", preset.name, preset.description));
                }
                return Output::ok(out.trim_end().to_string());
            }
            let mut config = match load_config() {
                Ok(config) => config,
                Err(output) => return output,
            };
            if requested != "default" && tipple_tui::keymap::preset(&requested).is_none() {
                let names: Vec<&str> = tipple_tui::keymap::PRESETS
                    .iter()
                    .map(|preset| preset.name)
                    .collect();
                return Output::error(format!(
                    "tipple keys: unknown preset `{requested}` (available: {}, default)",
                    names.join(", ")
                ));
            }
            config.keys.clear();
            if requested != "default" {
                config.keys.insert("preset".to_string(), requested.clone());
            }
            match tipple_config::save(&config) {
                Ok(()) => Output::ok(if requested == "default" {
                    "keybindings reset to defaults".to_string()
                } else {
                    format!("keybindings preset = {requested}")
                }),
                Err(err) => Output::error(format!("tipple keys: {err}")),
            }
        }
    }
}

fn themes_command(args: ThemesArgs) -> Output {
    let json = matches!(args.action, Some(ThemesAction::List { json: true }));
    let catalog = tipple_tui::theme::default_catalog();
    let active = active_theme_name();
    let text = if json {
        format_themes_json(&catalog, &active)
    } else {
        format_themes(&catalog, &active)
    };
    let mut output = Output::ok(text);
    if !catalog.warnings().is_empty() {
        output.stderr = format!("{}\n", catalog.warnings().join("\n"));
    }
    output
}

fn active_theme_name() -> String {
    let configured = load_config()
        .map(|config| config.general.theme)
        .unwrap_or_default();
    let trimmed = configured.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "default" {
        tipple_tui::theme::DEFAULT_THEME.to_string()
    } else {
        trimmed
    }
}

fn format_themes_json(catalog: &tipple_tui::theme::ThemeCatalog, active: &str) -> String {
    let themes: Vec<_> = catalog
        .entries()
        .map(|(theme, source, path)| {
            serde_json::json!({
                "name": theme.name,
                "source": source.label(),
                "path": path.map(|path| path.display().to_string()),
                "active": theme.name.eq_ignore_ascii_case(active),
            })
        })
        .collect();
    let payload = serde_json::json!({ "active": active, "themes": themes });
    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
}

fn skills_command(args: SkillsArgs) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let loader = tipple_config::SkillLoader::from_env(&cwd);
    let report = loader.load();
    match args.action {
        None => Output::ok(format_skills(&report.skills, &loader.project_dir())),
        Some(SkillsAction::List) => {
            Output::ok(format_skills(&report.skills, &loader.project_dir()))
        }
        Some(SkillsAction::Show { name }) => {
            let resolver = tipple_config::SkillResolver::from_skills(report.skills);
            match resolver.expand(&name) {
                Ok(instructions) => Output::ok(format!("{instructions}\n")),
                Err(_) => {
                    let available = resolver.names();
                    Output::error(format!(
                        "tipple skills: unknown skill: {name} (available: {})",
                        if available.is_empty() {
                            "none".to_string()
                        } else {
                            available.join(", ")
                        }
                    ))
                }
            }
        }
        Some(action) => match extension_commands::skills_action(action) {
            Some(output) => output,
            None => Output::ok(format_skills(&report.skills, &loader.project_dir())),
        },
    }
}

pub fn format_memory_list(
    entries: &[tipple_config::MemoryEntry],
    paths: &tipple_config::MemoryPaths,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("global  {}\n", paths.global.display()));
    let global: Vec<(usize, &tipple_config::MemoryEntry)> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.scope == tipple_config::MemoryScope::Global)
        .collect();
    if global.is_empty() {
        out.push_str("  (none)\n");
    }
    for (index, entry) in &global {
        out.push_str(&format!("  {}. {}\n", index + 1, entry.text));
    }
    out.push_str(&format!("project {}\n", paths.project.display()));
    let project: Vec<(usize, &tipple_config::MemoryEntry)> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.scope == tipple_config::MemoryScope::Project)
        .collect();
    if project.is_empty() {
        out.push_str("  (none)\n");
    }
    for (index, entry) in &project {
        out.push_str(&format!("  {}. {}\n", index + 1, entry.text));
    }
    out.push_str("add: tipple memory add \"text\" [--project]");
    out
}

fn memory_command(args: MemoryArgs) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let store = tipple_config::MemoryStore::from_project_root(&cwd);
    match args.action {
        None => match store.list() {
            Ok(entries) => Output::ok(format_memory_list(&entries, store.paths())),
            Err(err) => Output::error(format!("tipple memory: {err}")),
        },
        Some(MemoryAction::Add { text, project }) => {
            let text = text.join(" ");
            let scope = if project {
                tipple_config::MemoryScope::Project
            } else {
                tipple_config::MemoryScope::Global
            };
            match store.add(scope, &text) {
                Ok(entry) => Output::ok(format!(
                    "added to {} memory: {}",
                    scope.as_str(),
                    entry.text
                )),
                Err(err) => Output::error(format!("tipple memory: {err}")),
            }
        }
        Some(MemoryAction::Remove { target }) => {
            let target = target.join(" ");
            match remove_memory_entry(&store, &target) {
                Ok(message) => Output::ok(message),
                Err(err) => Output::error(format!("tipple memory: {}", memory_error_text(&err))),
            }
        }
    }
}

fn memory_error_text(err: &tipple_config::MemoryError) -> String {
    match err {
        tipple_config::MemoryError::Invalid(message)
            if message.starts_with("no memory entry")
                || message.starts_with("multiple entries") =>
        {
            message.clone()
        }
        _ => err.to_string(),
    }
}

fn remove_memory_entry(
    store: &tipple_config::MemoryStore,
    target: &str,
) -> Result<String, tipple_config::MemoryError> {
    let entries = store.list()?;
    if let Ok(index) = target.trim().parse::<usize>() {
        if index >= 1 && index <= entries.len() {
            let entry = &entries[index - 1];
            store.remove(Some(entry.scope), &entry.text)?;
            return Ok(format!(
                "removed {} memory entry {}: {}",
                entry.scope.as_str(),
                index,
                entry.text
            ));
        }
    }
    let removed = store.remove(None, target)?;
    if removed > 0 {
        return Ok(format!("removed memory entry: {}", target.trim()));
    }
    let needle = target.trim().to_ascii_lowercase();
    let matches: Vec<&tipple_config::MemoryEntry> = entries
        .iter()
        .filter(|entry| entry.text.to_ascii_lowercase().contains(&needle))
        .collect();
    if matches.len() == 1 {
        let entry = matches[0];
        store.remove(Some(entry.scope), &entry.text)?;
        return Ok(format!(
            "removed {} memory entry: {}",
            entry.scope.as_str(),
            entry.text
        ));
    }
    if matches.len() > 1 {
        return Err(tipple_config::MemoryError::Invalid(format!(
            "multiple entries match: {target}"
        )));
    }
    Err(tipple_config::MemoryError::Invalid(format!(
        "no memory entry matches: {target}"
    )))
}

fn knowledge_entry_json(entry: &tipple_config::KnowledgeEntry) -> serde_json::Value {
    serde_json::json!({
        "id": entry.id,
        "scope": entry.scope.as_str(),
        "text": entry.text,
        "tags": entry.tags,
        "source": entry.source,
        "created_at": entry.created_at,
        "updated_at": entry.updated_at,
    })
}

fn knowledge_command(args: KnowledgeArgs) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let store = tipple_config::KnowledgeStore::from_project_root(&cwd);
    let selected_scope = if args.global {
        Some(tipple_config::KnowledgeScope::Global)
    } else {
        None
    };
    match args.action {
        None => {
            let entries = match selected_scope {
                Some(scope) => store.list_scope(scope),
                None => store.list(),
            };
            match entries {
                Ok(entries) => {
                    if args.json {
                        let values: Vec<serde_json::Value> =
                            entries.iter().map(knowledge_entry_json).collect();
                        Output::ok(serde_json::to_string_pretty(&values).unwrap_or_default())
                    } else if entries.is_empty() {
                        Output::ok("No knowledge entries.".to_string())
                    } else {
                        let hits: Vec<tipple_config::KnowledgeHit> = entries
                            .into_iter()
                            .map(|entry| tipple_config::KnowledgeHit { entry, score: 0 })
                            .collect();
                        Output::ok(tipple_config::format_hits(&hits, 64_000))
                    }
                }
                Err(err) => Output::error(format!("tipple knowledge: {err}")),
            }
        }
        Some(KnowledgeAction::Add { text, tag, source }) => {
            let content = text.join(" ");
            let scope = selected_scope.unwrap_or(tipple_config::KnowledgeScope::Project);
            match store.add(scope, &content, &tag, source.as_deref()) {
                Ok(entry) => {
                    if args.json {
                        Output::ok(
                            serde_json::to_string_pretty(&knowledge_entry_json(&entry))
                                .unwrap_or_default(),
                        )
                    } else {
                        Output::ok(format!(
                            "added to {} knowledge: {} [{}]",
                            entry.scope.as_str(),
                            entry.text,
                            entry.id
                        ))
                    }
                }
                Err(err) => Output::error(format!("tipple knowledge: {err}")),
            }
        }
        Some(KnowledgeAction::Search { query, limit }) => {
            let query = query.join(" ");
            match store.search(&query, selected_scope, limit.clamp(1, 50)) {
                Ok(hits) => {
                    if args.json {
                        let values: Vec<serde_json::Value> = hits
                            .iter()
                            .map(|hit| {
                                let mut value = knowledge_entry_json(&hit.entry);
                                if let Some(object) = value.as_object_mut() {
                                    object.insert(
                                        "score".to_string(),
                                        serde_json::Value::from(hit.score),
                                    );
                                }
                                value
                            })
                            .collect();
                        Output::ok(serde_json::to_string_pretty(&values).unwrap_or_default())
                    } else if hits.is_empty() {
                        Output::ok("No matching knowledge entries.".to_string())
                    } else {
                        Output::ok(tipple_config::format_hits(&hits, 64_000))
                    }
                }
                Err(err) => Output::error(format!("tipple knowledge: {err}")),
            }
        }
        Some(KnowledgeAction::Remove { target }) => {
            let target = target.join(" ");
            let scope = selected_scope.unwrap_or(tipple_config::KnowledgeScope::Project);
            match store.remove(Some(scope), &target) {
                Ok(removed) => {
                    if removed == 0 {
                        Output::error(format!(
                            "tipple knowledge: no knowledge entry matches: {target}"
                        ))
                    } else {
                        Output::ok(format!(
                            "removed {removed} knowledge entr{}",
                            if removed == 1 { "y" } else { "ies" }
                        ))
                    }
                }
                Err(err) => Output::error(format!("tipple knowledge: {err}")),
            }
        }
        Some(KnowledgeAction::Ingest { path }) => {
            let root = match path {
                Some(path) if path.is_absolute() => path,
                Some(path) => cwd.join(path),
                None => cwd.clone(),
            };
            let scope = selected_scope.unwrap_or(tipple_config::KnowledgeScope::Project);
            match store.ingest_docs(&root, scope) {
                Ok(report) => {
                    if args.json {
                        Output::ok(
                            serde_json::json!({
                                "files_scanned": report.files_scanned,
                                "files_ingested": report.files_ingested,
                                "chunks_added": report.chunks_added,
                                "chunks_unchanged": report.chunks_unchanged,
                                "entries_removed": report.entries_removed,
                                "truncated": report.truncated,
                            })
                            .to_string(),
                        )
                    } else {
                        Output::ok(format!(
                            "ingested {} chunks from {} files ({} unchanged, {} removed){}",
                            report.chunks_added,
                            report.files_ingested,
                            report.chunks_unchanged,
                            report.entries_removed,
                            if report.truncated {
                                ", store cap reached"
                            } else {
                                ""
                            }
                        ))
                    }
                }
                Err(err) => Output::error(format!("tipple knowledge: {err}")),
            }
        }
    }
}

fn usage_totals_json(totals: &tipple_tui::usage::UsageTotalsView) -> serde_json::Value {
    serde_json::json!({
        "cost_usd": totals.cost_micros as f64 / 1_000_000.0,
        "input_tokens": totals.input_tokens,
        "output_tokens": totals.output_tokens,
        "cache_creation_input_tokens": totals.cache_creation_input_tokens,
        "cache_read_input_tokens": totals.cache_read_input_tokens,
        "requests": totals.requests,
    })
}

pub fn usage_json_value(view: &tipple_tui::usage::UsageView, days: u64) -> serde_json::Value {
    let by_model: serde_json::Map<String, serde_json::Value> = view
        .by_model
        .iter()
        .map(|(name, totals)| (name.clone(), usage_totals_json(totals)))
        .collect();
    let by_provider: serde_json::Map<String, serde_json::Value> = view
        .by_provider
        .iter()
        .map(|(name, totals)| (name.clone(), usage_totals_json(totals)))
        .collect();
    let last_days: Vec<serde_json::Value> = view
        .last_days
        .iter()
        .map(|day| {
            serde_json::json!({
                "day": day.day,
                "cost_usd": day.totals.cost_micros as f64 / 1_000_000.0,
                "input_tokens": day.totals.input_tokens,
                "output_tokens": day.totals.output_tokens,
                "cache_creation_input_tokens": day.totals.cache_creation_input_tokens,
                "cache_read_input_tokens": day.totals.cache_read_input_tokens,
                "requests": day.totals.requests,
            })
        })
        .collect();
    let session = view.session.as_ref().map(|session| {
        let turns: Vec<serde_json::Value> = session
            .turns
            .iter()
            .map(|turn| {
                serde_json::json!({
                    "turn": turn.turn,
                    "requests": turn.requests,
                    "tokens": turn.tokens,
                    "cost_usd": turn.cost_micros as f64 / 1_000_000.0,
                })
            })
            .collect();
        serde_json::json!({
            "session": session.session,
            "cost_usd": session.totals.cost_micros as f64 / 1_000_000.0,
            "requests": session.totals.requests,
            "turns": turns,
        })
    });
    serde_json::json!({
        "days": days,
        "total": usage_totals_json(&view.total),
        "today": usage_totals_json(&view.today),
        "last_days": last_days,
        "by_model": by_model,
        "by_provider": by_provider,
        "session": session,
    })
}

pub fn format_usage_report(view: &tipple_tui::usage::UsageView, days: usize) -> String {
    tipple_tui::usage::summary_lines(view, days, 12).join("\n")
}

pub fn format_usage_json(view: &tipple_tui::usage::UsageView, days: u64) -> String {
    serde_json::to_string_pretty(&usage_json_value(view, days)).unwrap_or_default()
}

fn worklog_filter(
    session: Option<String>,
    task: Option<String>,
    since: Option<u64>,
) -> tipple_session::WorklogFilter {
    let since_ms = since.map(|days| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        now.saturating_sub(days.saturating_mul(86_400_000))
    });
    tipple_session::WorklogFilter {
        session_id: session,
        task,
        since: since_ms,
    }
}

fn worklog_output(stdout: String, skipped: usize) -> Output {
    let mut output = Output::ok(stdout);
    if skipped > 0 {
        output.stderr = format!(
            "warning: skipped {skipped} unreadable worklog line{} in entries.jsonl\n",
            if skipped == 1 { "" } else { "s" }
        );
    }
    output
}

fn worklog_command(args: WorklogArgs) -> Output {
    let store = tipple_session::WorklogStore::default_store();
    match args.action {
        None | Some(WorklogAction::Status) => match store.active() {
            Ok(Some(timer)) => Output::ok(format!(
                "running: {} (since {}, session={})\n",
                timer.task,
                tipple_session::format_timestamp(timer.started_at),
                timer.session_id.as_deref().unwrap_or("unassigned")
            )),
            Ok(None) => Output::ok("no timer running\n".to_string()),
            Err(err) => Output::error(format!("tipple worklog: {err}")),
        },
        Some(WorklogAction::Start { task, session }) => {
            match store.start(&task, session.as_deref()) {
                Ok(timer) => Output::ok(format!(
                    "started timer for {} at {}\n",
                    timer.task,
                    tipple_session::format_timestamp(timer.started_at)
                )),
                Err(err) => Output::error(format!("tipple worklog: {err}")),
            }
        }
        Some(WorklogAction::Stop) => match store.stop() {
            Ok(entry) => Output::ok(format!("{}\n", tipple_session::format_entry_line(&entry))),
            Err(err) => Output::error(format!("tipple worklog: {err}")),
        },
        Some(WorklogAction::Add {
            task,
            minutes,
            session,
            note,
        }) => {
            if !minutes.is_finite() || minutes <= 0.0 {
                return Output::usage("tipple worklog: minutes must be positive".to_string());
            }
            let duration_ms = (minutes * 60_000.0).round() as u64;
            match store.add(&task, session.as_deref(), duration_ms, note.as_deref()) {
                Ok(entry) => Output::ok(format!("{}\n", tipple_session::format_entry_line(&entry))),
                Err(err) => Output::error(format!("tipple worklog: {err}")),
            }
        }
        Some(WorklogAction::List {
            session,
            task,
            since,
            json,
        }) => {
            let filter = worklog_filter(session, task, since);
            match store.filter_with_skipped(&filter) {
                Ok((entries, skipped)) if json => match serde_json::to_string_pretty(&entries) {
                    Ok(json) => worklog_output(format!("{json}\n"), skipped),
                    Err(err) => Output::error(format!("tipple worklog: {err}")),
                },
                Ok((entries, skipped)) => {
                    worklog_output(tipple_session::format_entries(&entries), skipped)
                }
                Err(err) => Output::error(format!("tipple worklog: {err}")),
            }
        }
        Some(WorklogAction::Summary {
            session,
            task,
            since,
            json,
        }) => {
            let filter = worklog_filter(session, task, since);
            match store.filter_with_skipped(&filter) {
                Ok((entries, skipped)) => {
                    let summary = store.summary(&entries);
                    if json {
                        match serde_json::to_string_pretty(&summary) {
                            Ok(json) => worklog_output(format!("{json}\n"), skipped),
                            Err(err) => Output::error(format!("tipple worklog: {err}")),
                        }
                    } else {
                        worklog_output(tipple_session::format_summary(&summary), skipped)
                    }
                }
                Err(err) => Output::error(format!("tipple worklog: {err}")),
            }
        }
    }
}

const MAX_ANALYTICS_DAYS: u64 = 3650;

fn usage_command(args: UsageArgs) -> Output {
    let window = args.days.clamp(1, MAX_ANALYTICS_DAYS);
    let days = window as usize;
    let view = match tipple_tui::usage::load_default(days) {
        Ok(view) => view,
        Err(err) => return Output::error(format!("tipple: usage: {err}")),
    };
    if args.json {
        Output::ok(format_usage_json(&view, window))
    } else {
        Output::ok(format_usage_report(&view, days))
    }
}

fn stats_command(args: StatsArgs) -> Output {
    let days = args.days.clamp(1, MAX_ANALYTICS_DAYS) as usize;
    let view = match tipple_tui::stats::load_default(days) {
        Ok(view) => view,
        Err(err) => return Output::error(format!("tipple: stats: {err}")),
    };
    if args.json {
        match serde_json::to_string_pretty(&tipple_tui::stats::stats_json(&view)) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple: stats: {err}")),
        }
    } else {
        Output::ok(format!("{}\n", tipple_tui::stats::format_stats(&view)))
    }
}

async fn audit_command(args: AuditArgs, cwd: Option<PathBuf>) -> Output {
    let directory =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    if args.fix {
        return match tipple_tools::audit::run_audit_fix(&directory, config.tools.audit.timeout)
            .await
        {
            Ok(result) if args.json => match serde_json::to_string_pretty(&result) {
                Ok(json) => Output::ok(format!("{json}\n")),
                Err(err) => Output::error(format!("tipple audit: {err}")),
            },
            Ok(result) => {
                let text = tipple_tools::audit::format_audit_fix(&result);
                let ok = result
                    .get("ok")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                if ok {
                    Output::ok(format!("{text}\n"))
                } else {
                    Output::error(text)
                }
            }
            Err(err) => Output::error(format!("tipple audit: {err}")),
        };
    }
    let override_command = args
        .command
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or(if config.tools.audit.command.trim().is_empty() {
            None
        } else {
            Some(config.tools.audit.command.clone())
        });
    match tipple_tools::audit::run_audit(
        &directory,
        override_command.as_deref(),
        config.tools.audit.timeout,
    )
    .await
    {
        Ok(result) => {
            let ok = result
                .get("ok")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let text = if args.json {
                match serde_json::to_string_pretty(&result) {
                    Ok(json) => format!("{json}\n"),
                    Err(err) => return Output::error(format!("tipple audit: {err}")),
                }
            } else {
                format!("{}\n", tipple_tools::audit::format_audit_report(&result))
            };
            if ok {
                Output::ok(text)
            } else {
                Output {
                    stdout: text,
                    stderr: String::new(),
                    code: 1,
                }
            }
        }
        Err(err) => Output::error(format!("tipple audit: {err}")),
    }
}

async fn health_command(args: HealthArgs) -> Output {
    let paths = if args.paths.is_empty() {
        vec![std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))]
    } else {
        args.paths.clone()
    };
    let options = tipple_tools::health::HealthOptions {
        days: args.days,
        limit: args.limit,
        skip_issues: args.no_issues,
        ..tipple_tools::health::HealthOptions::default()
    };
    let mut reports = Vec::new();
    for path in &paths {
        if !path.is_dir() {
            return Output::error(format!(
                "tipple health: {} is not a directory",
                path.display()
            ));
        }
        let absolute = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        reports.push(tipple_tools::health::collect(&absolute, &options).await);
    }
    if args.html {
        return Output::ok(format!("{}\n", tipple_tools::health::render_html(&reports)));
    }
    if args.json {
        let value = if reports.len() == 1 {
            reports[0].clone()
        } else {
            serde_json::Value::Array(reports)
        };
        return match serde_json::to_string_pretty(&value) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple health: {err}")),
        };
    }
    let text: Vec<String> = reports
        .iter()
        .map(tipple_tools::health::format_health)
        .collect();
    Output::ok(format!("{}\n", text.join("\n\n")))
}

async fn dashboard_serve_command(args: DashboardServeArgs) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let token = args
        .token
        .clone()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(tipple_server::web::generate_token);
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let state = dashboard_serve::DashboardServerState::new(
        cwd,
        token.clone(),
        args.days,
        args.session_limit,
        args.no_issues,
    )
    .with_config(config);
    let (addr, task) = match dashboard_serve::bind_dashboard(args.port, state).await {
        Ok(value) => value,
        Err(err) => return Output::error(format!("tipple dashboard serve: {err}")),
    };
    let url = format!("http://{addr}/?token={token}");
    if args.print_url {
        task.abort();
        return Output::ok(format!("{url}\n"));
    }
    println!("Tipple dashboard: {url}");
    println!("Local only (127.0.0.1). Press Ctrl+C to stop.");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let _ = tokio::signal::ctrl_c().await;
    task.abort();
    Output::ok(String::new())
}

async fn dashboard_command(args: DashboardArgs) -> Output {
    if let Some(DashboardAction::Serve(serve)) = args.action {
        return dashboard_serve_command(serve).await;
    }
    let paths = if args.paths.is_empty() {
        vec![std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))]
    } else {
        args.paths.clone()
    };
    for path in &paths {
        if !path.is_dir() {
            return Output::error(format!(
                "tipple dashboard: {} is not a directory",
                path.display()
            ));
        }
    }
    let options = dashboard::DashboardOptions {
        days: args.days,
        limit: args.limit,
        skip_issues: args.no_issues,
        session_limit: args.session_limit,
    };
    let value = dashboard::collect(&paths, &options).await;
    if args.html {
        let reports: Vec<serde_json::Value> = value
            .get("workspaces")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        return Output::ok(format!("{}\n", dashboard::render_html(&value, &reports)));
    }
    if args.json {
        return match serde_json::to_string_pretty(&value) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple dashboard: {err}")),
        };
    }
    Output::ok(format!("{}\n", dashboard::format_dashboard(&value)))
}

fn filter_upgrades(value: serde_json::Value, packages: &[String]) -> serde_json::Value {
    if packages.is_empty() {
        return value;
    }
    let mut object = match value {
        serde_json::Value::Object(object) => object,
        other => return other,
    };
    for key in ["safe", "risky"] {
        if let Some(items) = object
            .get_mut(key)
            .and_then(serde_json::Value::as_array_mut)
        {
            items.retain(|item| {
                item.get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(|name| {
                        packages
                            .iter()
                            .any(|wanted| wanted == name || wanted.ends_with(&format!(":{name}")))
                    })
                    .unwrap_or(false)
            });
        }
    }
    let safe_count = object
        .get("safe")
        .and_then(serde_json::Value::as_array)
        .map(|items| items.len())
        .unwrap_or(0);
    let risky_count = object
        .get("risky")
        .and_then(serde_json::Value::as_array)
        .map(|items| items.len())
        .unwrap_or(0);
    object.insert("safe_count".to_string(), serde_json::json!(safe_count));
    object.insert("risky_count".to_string(), serde_json::json!(risky_count));
    serde_json::Value::Object(object)
}

async fn upgrades_command(args: UpgradesArgs) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let timeout = args.timeout.unwrap_or(0);
    if args.apply {
        return match tipple_tools::upgrades::apply(&cwd, &args.packages, true, args.all, timeout)
            .await
        {
            Ok(result) => {
                let ok = result
                    .get("ok")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let rendered = if args.json {
                    serde_json::to_string_pretty(&result)
                        .map(|json| format!("{json}\n"))
                        .map_err(|err| format!("tipple upgrades: {err}"))
                } else {
                    Ok(format!(
                        "{}\n",
                        tipple_tools::upgrades::format_apply(&result)
                    ))
                };
                match rendered {
                    Ok(stdout) => Output {
                        stdout,
                        stderr: String::new(),
                        code: if ok { 0 } else { 1 },
                    },
                    Err(err) => Output::error(err),
                }
            }
            Err(err) => Output::error(format!("tipple upgrades: {err}")),
        };
    }
    match tipple_tools::upgrades::propose(&cwd, timeout).await {
        Ok(result) => {
            let result = filter_upgrades(result, &args.packages);
            if args.json {
                match serde_json::to_string_pretty(&result) {
                    Ok(json) => Output::ok(format!("{json}\n")),
                    Err(err) => Output::error(format!("tipple upgrades: {err}")),
                }
            } else {
                Output::ok(format!(
                    "{}\n",
                    tipple_tools::upgrades::format_upgrades(&result)
                ))
            }
        }
        Err(err) => Output::error(format!("tipple upgrades: {err}")),
    }
}

fn config_command(args: ConfigArgs) -> Output {
    let paths = tipple_config::paths();
    let exists = paths.config_file.is_file();
    let base = match tipple_config::load_from(&paths.config_file) {
        Ok(config) => config,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    let detailed = match tipple_config::load_detailed() {
        Ok(loaded) => Some(loaded),
        Err(err) => {
            if matches!(&args.action, Some(ConfigAction::Profile(_))) {
                None
            } else {
                return Output::error(format!("tipple: {err}"));
            }
        }
    };
    let config = detailed
        .as_ref()
        .map(|loaded| loaded.config.clone())
        .unwrap_or_else(|| base.clone());
    match args.action {
        None => {
            let mut report = format_config_report(&paths.config_file, exists, &config);
            match detailed
                .as_ref()
                .and_then(|loaded| loaded.profile.as_deref())
            {
                Some(profile) => report.push_str(&format!("profile: {profile}\n")),
                None => report.push_str("profile: none\n"),
            }
            Output::ok(report)
        }
        Some(ConfigAction::Profile(args)) => config_commands::profile_command(args.action),
        Some(ConfigAction::List { json }) => {
            let report = if json {
                config_commands::format_config_list_json(&config)
            } else {
                config_commands::format_config_list(&config)
            };
            Output::ok(report)
        }
        Some(ConfigAction::Get { key }) => {
            match config_commands::config_value_for_key(&config, &key) {
                Ok(value) => Output::ok(format!("{key} = {value}\n")),
                Err(err) => Output::error(format!("tipple config: {err}")),
            }
        }
        Some(ConfigAction::Show) => Output::ok(config_commands::format_config_show(&config)),
        Some(ConfigAction::Diff { json }) => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            match config_commands::config_diff(&paths, &cwd, &|key| std::env::var(key).ok(), json) {
                Ok(report) => Output::ok(report),
                Err(err) => Output::error(format!("tipple config: {err}")),
            }
        }
        Some(ConfigAction::Validate { json }) => {
            let themes = tipple_tui::theme::theme_names();
            let mut issues = config_commands::validate_config(
                &config,
                &themes,
                known_providers(),
                &editor_program_exists,
            );
            if let Ok(contents) = std::fs::read_to_string(&paths.config_file) {
                issues.extend(config_commands::unknown_key_issues(&contents));
            }
            let report = if json {
                config_commands::format_validation_json(
                    &paths.config_file,
                    exists,
                    &config,
                    &issues,
                )
            } else {
                config_commands::format_validation_report(
                    &paths.config_file,
                    exists,
                    &config,
                    &issues,
                )
            };
            Output {
                stdout: report,
                stderr: String::new(),
                code: if config_commands::has_errors(&issues) {
                    1
                } else {
                    0
                },
            }
        }
        Some(ConfigAction::Migrate) => match tipple_config::migrate_from(&paths.config_file) {
            Ok(outcome) if outcome.created => Output::ok(format!(
                "created config at {} (version {})\n",
                paths.config_file.display(),
                outcome.to
            )),
            Ok(outcome) if outcome.backup.is_none() => {
                Output::ok(format!("config is already at version {}\n", outcome.to))
            }
            Ok(outcome) => {
                let from = if outcome.from == 0 {
                    "unversioned".to_string()
                } else {
                    outcome.from.to_string()
                };
                let backup = outcome
                    .backup
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                Output::ok(format!(
                    "migrated {} from version {from} to version {} (backup: {backup})\n",
                    paths.config_file.display(),
                    outcome.to
                ))
            }
            Err(err) => Output::error(format!("tipple config: {err}")),
        },
        Some(ConfigAction::Set { key, value }) => {
            let mut updated = base;
            let themes = tipple_tui::theme::theme_names();
            let changed = match config_commands::apply_config_set(
                &mut updated,
                &key,
                &value,
                &themes,
                known_providers(),
            ) {
                Ok(changed) => changed,
                Err(err) => return Output::error(format!("tipple config: {err}")),
            };
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let project_policy = if key.trim() == "policy.preset" {
                config_commands::project_policy_preset_path(&cwd)
            } else {
                None
            };
            if let Some(path) = project_policy {
                let preset = updated.policy.preset.label();
                return match config_commands::set_project_policy_preset(&path, preset) {
                    Ok(()) => {
                        Output::ok(format!("{changed} (project policy {})\n", path.display()))
                    }
                    Err(err) => Output::error(format!("tipple config: {err}")),
                };
            }
            match config_commands::update_user_config(
                &paths.config_file,
                &key,
                &value,
                &themes,
                known_providers(),
            ) {
                Ok(changed) => Output::ok(format!("{changed}\n")),
                Err(err) => Output::error(format!("tipple config: {err}")),
            }
        }
        Some(ConfigAction::Unset { key, json }) => {
            config_commands::unset_config_key(&paths.config_file, &key, json)
        }
    }
}

fn remote_workspace(config: &tipple_config::Config, cwd: &Path) -> PathBuf {
    config
        .remote
        .workspace
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(|path| {
            let candidate = PathBuf::from(path);
            if candidate.is_absolute() {
                candidate
            } else {
                cwd.join(candidate)
            }
        })
        .unwrap_or_else(|| cwd.to_path_buf())
}

fn remote_error_output(prefix: &str, err: impl std::fmt::Display, json: bool) -> Output {
    let message = format!("{prefix}: {err}");
    if json {
        Output {
            stdout: format!("{}\n", serde_json::json!({"error": message})),
            stderr: String::new(),
            code: 1,
        }
    } else {
        Output::error(message)
    }
}

async fn remote_command(args: RemoteArgs) -> Output {
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let current = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match args.action {
        None => {
            let status = tipple_tools::remote::status(&config.remote, &current);
            Output::ok(tipple_tools::remote::format_status(&status))
        }
        Some(RemoteAction::Status { cwd: None, json }) => {
            let status = tipple_tools::remote::status(&config.remote, &current);
            if json {
                Output::ok(remote_status_json(&status))
            } else {
                Output::ok(tipple_tools::remote::format_status(&status))
            }
        }
        Some(RemoteAction::Status {
            cwd: Some(dir),
            json,
        }) => {
            let root = resolve_cli_cwd(&dir);
            let status = tipple_tools::remote::status(&config.remote, &root);
            if json {
                Output::ok(remote_status_json(&status))
            } else {
                Output::ok(tipple_tools::remote::format_status(&status))
            }
        }
        Some(RemoteAction::Run {
            target,
            cwd,
            timeout_ms,
            json,
            command,
        }) => {
            let text = command.join(" ");
            if text.trim().is_empty() {
                return Output::usage("tipple remote run: command must not be empty".to_string());
            }
            if let Some(target) = &target {
                let normalized = tipple_tools::remote::normalize_target(target);
                if !normalized.is_empty()
                    && !tipple_tools::remote::TARGETS.contains(&normalized.as_str())
                {
                    return Output::usage(format!(
                        "tipple remote run: unknown target `{target}` (expected {})",
                        tipple_tools::remote::TARGETS.join(", ")
                    ));
                }
            }
            let root = cwd
                .as_deref()
                .map(resolve_cli_cwd)
                .unwrap_or_else(|| current.clone());
            let workspace = remote_workspace(&config, &current);
            match tipple_tools::remote::run_command(
                &config.remote,
                target.as_deref(),
                &workspace,
                &root,
                &text,
                timeout_ms,
            )
            .await
            {
                Ok(run) => {
                    if json {
                        let value = serde_json::json!({
                            "target": run.target,
                            "output": run.output,
                            "exit_code": run.exit_code,
                            "timed_out": run.timed_out,
                        });
                        Output {
                            stdout: format!(
                                "{}\n",
                                serde_json::to_string_pretty(&value).unwrap_or_default()
                            ),
                            stderr: String::new(),
                            code: run.exit_code,
                        }
                    } else {
                        let mut stdout = run.output;
                        if !stdout.is_empty() && !stdout.ends_with('\n') {
                            stdout.push('\n');
                        }
                        Output {
                            stdout,
                            stderr: String::new(),
                            code: run.exit_code,
                        }
                    }
                }
                Err(err) => remote_error_output("tipple remote run", err, json),
            }
        }
        Some(RemoteAction::Sync { cwd, json }) => {
            let root = cwd
                .as_deref()
                .map(resolve_cli_cwd)
                .unwrap_or_else(|| current.clone());
            let workspace = remote_workspace(&config, &root);
            match tipple_tools::remote::sync_workspace(&config.remote, &workspace, None).await {
                Ok(report) => {
                    if json {
                        let value = serde_json::json!({
                            "synced": true,
                            "message": report,
                        });
                        Output::ok(serde_json::to_string_pretty(&value).unwrap_or_default())
                    } else {
                        Output::ok(format!("{report}\n"))
                    }
                }
                Err(err) => remote_error_output("tipple remote sync", err, json),
            }
        }
        Some(RemoteAction::Copy {
            cwd,
            timeout_ms,
            from,
            json,
            source,
            destination,
        }) => {
            let base = cwd
                .as_deref()
                .map(resolve_cli_cwd)
                .unwrap_or_else(|| current.clone());
            let resolve_local = |path: &str| {
                let candidate = PathBuf::from(path);
                if candidate.is_absolute() {
                    candidate
                } else {
                    base.join(candidate)
                }
            };
            let result = if from {
                let local_path = resolve_local(&destination);
                tipple_tools::remote::copy_from_remote(
                    &config.remote,
                    &source,
                    &local_path,
                    timeout_ms,
                )
                .await
            } else {
                let local_path = resolve_local(&source);
                tipple_tools::remote::copy_to_remote(
                    &config.remote,
                    &local_path,
                    &destination,
                    timeout_ms,
                )
                .await
            };
            match result {
                Ok(run) => {
                    if json {
                        let value = serde_json::json!({
                            "direction": if from { "remote-to-local" } else { "local-to-remote" },
                            "source": source,
                            "destination": destination,
                            "output": run.output,
                            "exit_code": run.exit_code,
                            "timed_out": run.timed_out,
                        });
                        Output {
                            stdout: format!(
                                "{}\n",
                                serde_json::to_string_pretty(&value).unwrap_or_default()
                            ),
                            stderr: String::new(),
                            code: run.exit_code,
                        }
                    } else {
                        let mut stdout = run.output;
                        if !stdout.is_empty() && !stdout.ends_with('\n') {
                            stdout.push('\n');
                        }
                        Output {
                            stdout,
                            stderr: String::new(),
                            code: run.exit_code,
                        }
                    }
                }
                Err(err) => remote_error_output("tipple remote copy", err, json),
            }
        }
    }
}

fn remote_status_json(status: &tipple_tools::remote::RemoteStatus) -> String {
    let value = serde_json::json!({
        "target": status.target,
        "docker": status.docker_program,
        "ssh": status.ssh_program,
        "rsync": status.rsync_program,
        "ssh_profile": status.ssh_profile,
        "ssh_error": status.ssh_error,
        "devcontainer_config": status
            .devcontainer_config
            .as_ref()
            .map(|path| path.display().to_string()),
        "devcontainer_image": status.devcontainer_image,
        "docker_image": status.docker_image,
        "docker_container": status.docker_container,
        "ssh_destination": status.ssh_destination,
        "workspace": status.workspace.display().to_string(),
    });
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

fn resolve_cli_cwd(dir: &Path) -> PathBuf {
    if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(dir))
            .unwrap_or_else(|_| dir.to_path_buf())
    }
}

pub fn format_semantic_results(
    query: &str,
    outcome: &tipple_tools::semantic::SemanticOutcome,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "semantic search \"{query}\" · ranking: {} · {} hit(s)\n",
        outcome.ranking,
        outcome.hits.len()
    ));
    for warning in &outcome.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    for hit in &outcome.hits {
        let symbol = hit
            .symbol
            .as_deref()
            .map(|name| format!(" · {name}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}:{}-{}{} · score {:.2}\n",
            hit.path, hit.start_line, hit.end_line, symbol, hit.score
        ));
        out.push_str(&format!("  {}\n", hit.snippet));
        out.push_str(&format!("  why: {}\n", hit.reason));
    }
    if outcome.hits.is_empty() {
        out.push_str("no semantic matches\n");
    }
    out
}

pub fn format_semantic_json(
    query: &str,
    outcome: &tipple_tools::semantic::SemanticOutcome,
) -> String {
    let hits: Vec<serde_json::Value> = outcome
        .hits
        .iter()
        .map(|hit| {
            serde_json::json!({
                "path": hit.path,
                "start_line": hit.start_line,
                "end_line": hit.end_line,
                "symbol": hit.symbol,
                "score": hit.score,
                "snippet": hit.snippet,
                "reason": hit.reason,
            })
        })
        .collect();
    let value = serde_json::json!({
        "query": query,
        "ranking": outcome.ranking,
        "backend": outcome.backend,
        "hits": hits,
        "warnings": outcome.warnings,
        "stats": {
            "files": outcome.stats.files_indexed + outcome.stats.files_reused,
            "files_updated": outcome.stats.files_updated,
            "files_reused": outcome.stats.files_reused,
            "files_removed": outcome.stats.files_removed,
            "files_skipped": outcome.stats.files_skipped,
            "chunks": outcome.stats.chunks,
            "chunks_embedded": outcome.stats.chunks_embedded,
        },
    });
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

fn search_command(args: SearchArgs) -> Output {
    let query = args.query.join(" ");
    if query.trim().is_empty() {
        return Output::usage("tipple: search query must not be empty".to_string());
    }
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let root = args.cwd.clone().unwrap_or_else(|| PathBuf::from("."));
    let state_dir = tipple_config::paths().state_dir;
    let progress = |message: &str| eprintln!("{message}");
    let outcome = match tipple_tools::semantic::search(
        &root,
        &state_dir,
        &config.semantic_search,
        query.trim(),
        args.limit,
        args.rebuild,
        Some(&progress),
    ) {
        Ok(outcome) => outcome,
        Err(err) => return Output::error(format!("tipple search: {err}")),
    };
    if args.json {
        Output::ok(format_semantic_json(query.trim(), &outcome))
    } else {
        Output::ok(format_semantic_results(query.trim(), &outcome))
    }
}

fn code_search_command(args: CodeSearchArgs) -> Output {
    let query = args.query.join(" ");
    if query.trim().is_empty() {
        return Output::usage("tipple: code-search query must not be empty".to_string());
    }
    let root = args.cwd.clone().unwrap_or_else(|| PathBuf::from("."));
    let state_dir = tipple_config::paths().state_dir;
    let limit = args.limit.unwrap_or(20).min(100);
    let (hits, stats) = match tipple_tools::code_index::search_workspace(
        &root,
        &state_dir,
        query.trim(),
        limit,
        args.rebuild,
    ) {
        Ok(outcome) => outcome,
        Err(err) => return Output::error(format!("tipple code-search: {err}")),
    };
    if args.json {
        let value = serde_json::json!({
            "query": query.trim(),
            "hits": hits,
            "stats": {
                "files_indexed": stats.files_indexed,
                "files_skipped": stats.files_skipped,
                "files_removed": stats.files_removed,
                "symbols": stats.symbols
            }
        });
        return Output::ok(serde_json::to_string_pretty(&value).unwrap_or_default());
    }
    let mut lines = Vec::new();
    for hit in &hits {
        lines.push(format!(
            "{}:{}  [{}] {}  ({})",
            hit.path, hit.line, hit.kind, hit.name, hit.score
        ));
    }
    lines.push(format!(
        "index: {} indexed, {} skipped, {} removed, {} symbols",
        stats.files_indexed, stats.files_skipped, stats.files_removed, stats.symbols
    ));
    Output::ok(lines.join("\n"))
}

fn editor_program_exists(program: &str) -> bool {
    if program.contains(std::path::MAIN_SEPARATOR) || program.contains('/') {
        return Path::new(program).is_file();
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(program).is_file())
}

pub fn setup_logging(flag: Option<&str>) {
    let config = tipple_config::load().unwrap_or_default();
    let state_dir = tipple_config::paths().state_dir;
    if let Some(path) = logging::init_from_config(flag, &config, &state_dir) {
        logging::info("cli", format!("logging to {}", path.display()));
    }
    logging::debug("cli", "command dispatched");
}

fn command_label(command: Option<&Command>) -> &'static str {
    match command {
        None => "tui",
        Some(Command::Init(_)) => "init",
        Some(Command::Run(_)) => "run",
        Some(Command::Chat(_)) => "chat",
        Some(Command::Models(_)) => "models",
        Some(Command::Provider(_)) => "provider",
        Some(Command::Auth(_)) => "auth",
        Some(Command::Sessions(_)) => "sessions",
        Some(Command::Pr(_)) => "pr",
        Some(Command::Ci(_)) => "ci",
        Some(Command::Issue(_)) => "issue",
        Some(Command::Commit(_)) => "commit",
        Some(Command::Usage(_)) => "usage",
        Some(Command::Memory(_)) => "memory",
        Some(Command::Update(_)) => "update",
        Some(Command::Config(_)) => "config",
        Some(Command::Mcp(_)) => "mcp",
        Some(Command::Agent(_)) => "agent",
        Some(Command::Doctor(_)) => "doctor",
        Some(Command::Hooks(_)) => "hooks",
        Some(Command::Undo(_)) => "undo",
        Some(Command::Policy(_)) => "policy",
        Some(Command::UndoTree(_)) => "undo-tree",
        Some(Command::Revert(_)) => "revert",
        Some(Command::Snapshot(_)) => "snapshot",
        Some(Command::Bisect(_)) => "bisect",
        Some(Command::Skills(_)) => "skills",
        Some(Command::Plugins(_)) => "plugins",
        Some(Command::Eval(_)) => "eval",
        Some(Command::Replay(_)) => "replay",
        Some(Command::Conflicts(_)) => "conflicts",
        Some(Command::Themes(_)) => "themes",
        Some(Command::Git(_)) => "git",
        Some(Command::Jobs(_)) => "jobs",
        Some(Command::Safeguard(_)) => "safeguard",
        Some(Command::Env(_)) => "env",
        Some(Command::Container(_)) => "container",
        Some(Command::Telemetry(_)) => "telemetry",
        Some(Command::Bug(_)) => "bug",
        Some(Command::Attach(_)) => "attach",
        Some(Command::Review(_)) => "review",
        Some(Command::Serve(_)) => "serve",
        Some(Command::Keys(_)) => "keys",
        Some(Command::Completions { .. }) => "completions",
        Some(Command::Signing(_)) => "signing",
        Some(Command::Protect(_)) => "protect",
        Some(Command::Audit(_)) => "audit",
        Some(Command::Worklog(_)) => "worklog",
        Some(Command::Local(_)) => "local",
        Some(Command::Search(_)) => "search",
        Some(Command::CodeSearch(_)) => "code-search",
        Some(Command::Swarm(_)) => "swarm",
        Some(Command::Team(_)) => "team",
        Some(Command::FixLast(_)) => "fix-last",
        Some(Command::RecordLast(_)) => "record-last",
        Some(Command::ShellHook { .. }) => "shell-hook",
        Some(Command::Docs(_)) => "docs",
        Some(Command::Codemod(_)) => "codemod",
        Some(Command::Artifacts(_)) => "artifacts",
        Some(Command::Notify(_)) => "notify",
        Some(Command::FailureLog(_)) => "failure-log",
        Some(Command::CrashReport(_)) => "crash-report",
        Some(Command::Man(_)) => "man",
        _ => "other",
    }
}

pub fn execute(cli: Cli) -> Output {
    if cli.version {
        return Output::ok(tipple_core::version_string());
    }
    if let Some(profile) = &cli.profile {
        std::env::set_var(tipple_config::profiles::PROFILE_ENV, profile);
    }
    if cli.offline {
        std::env::set_var("TIPPLETREE_OFFLINE", "1");
    }
    let agent = cli.agent.clone();
    let demo = cli.demo || tipple_tui::demo::demo_enabled();
    if cli.demo {
        std::env::set_var("TIPPLETREE_DEMO", "1");
    }
    if cli.safe {
        std::env::set_var(tipple_config::SAFE_MODE_ENV, "1");
    }
    if let Some(theme) = &cli.theme {
        if let Err(output) = apply_theme_override(theme) {
            return output;
        }
    }
    setup_logging(cli.log_level.as_deref());
    if let Err(output) = enter_workspace(&cli.cwd) {
        return output;
    }
    tipple_config::Telemetry::from_env().record(
        "command",
        command_label(cli.command.as_ref()),
        None,
    );
    if cli.interactive && cli.command.is_none() {
        return with_runtime(chat_command(ChatArgs::default(), agent, demo));
    }
    match cli.command {
        None => Output::ok(splash()),
        Some(Command::Init(args)) => init_commands::init_command(args),
        Some(Command::Migrate(args)) => migrate_command(args, cli.cwd.clone()),
        Some(Command::Conventions(args)) => conventions_command(args, cli.cwd.clone()),
        Some(Command::Run(args)) => with_runtime(run_command(args, agent, demo)),
        Some(Command::Sessions(args)) => with_runtime(sessions_command(args)),
        Some(Command::Chat(args)) => with_runtime(chat_command(args, agent, demo)),
        Some(Command::Models(args)) => models_command(args),
        Some(Command::Provider(args)) => {
            let (provider, json, timeout_ms) = match args.action {
                Some(ProviderAction::Status {
                    provider,
                    json,
                    timeout_ms,
                }) => (provider, json, timeout_ms),
                None => (None, false, provider_commands::DEFAULT_TIMEOUT_MS),
            };
            with_runtime(provider_commands::provider_status_command(
                provider.as_deref(),
                json,
                timeout_ms,
            ))
        }
        Some(Command::Auth(args)) => match args.action {
            None | Some(AuthAction::Status) => auth_status_command(),
            Some(AuthAction::Set { provider, key }) => auth_set_command(&provider, key),
            Some(AuthAction::Remove { provider }) => auth_remove_command(&provider),
            Some(AuthAction::Migrate) => auth_migrate_command(),
        },

        Some(Command::Usage(args)) => usage_command(args),
        Some(Command::Stats(args)) => stats_command(args),
        Some(Command::Audit(args)) => with_runtime(audit_command(args, cli.cwd.clone())),
        Some(Command::Health(args)) => with_runtime(health_command(args)),
        Some(Command::Dashboard(args)) => with_runtime(dashboard_command(args)),
        Some(Command::Upgrades(args)) => with_runtime(upgrades_command(args)),
        Some(Command::Worklog(args)) => worklog_command(args),
        Some(Command::Memory(args)) => memory_command(args),
        Some(Command::Knowledge(args)) => knowledge_command(args),
        Some(Command::Hooks(args)) => with_runtime(hooks_command(args)),
        Some(Command::Undo(args)) => undo_command(args),
        Some(Command::Policy(args)) => policy_command(args),
        Some(Command::UndoTree(args)) => undo_tree_command(args),
        Some(Command::Rewind(args)) => rewind_command(args),
        Some(Command::Revert(args)) => revert_command(args),
        Some(Command::Snapshot(args)) => snapshot_command(args),
        Some(Command::Preview(args)) => with_runtime(preview_command(args)),
        Some(Command::Bisect(args)) => with_runtime(bisect_command(args)),
        Some(Command::Skills(args)) => skills_command(args),
        Some(Command::Plugins(args)) => with_runtime(extension_commands::plugins_command(args)),
        Some(Command::Mock(args)) => with_runtime(mock_commands::mock_command(
            args.action.unwrap_or(MockAction::Check {
                routes: None,
                json: false,
            }),
        )),
        Some(Command::Search(args)) => search_command(args),
        Some(Command::CodeSearch(args)) => code_search_command(args),
        Some(Command::Eval(args)) => with_runtime(eval_commands::eval_command(args, demo)),
        Some(Command::Replay(args)) => {
            with_runtime(replay_commands::replay_command(args, cli.cwd.clone()))
        }
        Some(Command::Conflicts(args)) => {
            conflict_commands::conflicts_command(args, cli.cwd.clone())
        }
        Some(Command::Remote(args)) => with_runtime(remote_command(args)),
        Some(Command::Bench(args)) => with_runtime(bench_commands::bench_command(args, demo)),
        Some(Command::Perf(args)) => perf_commands::perf_command(args),
        Some(Command::Themes(args)) => themes_command(args),
        Some(Command::Git(args)) => git_command(args, cli.cwd.clone()),
        Some(Command::Jobs(args)) => jobs_command(args),
        Some(Command::Map(args)) => map_command(args, cli.cwd.clone()),
        Some(Command::FailureLog(args)) => failure_log_command(args, cli.cwd.clone()),
        Some(Command::CrashReport(args)) => crash_report_command(args),
        Some(Command::Impact(args)) => impact_command(args, cli.cwd.clone()),
        Some(Command::Hotspots(args)) => hotspots_command(args, cli.cwd.clone()),
        Some(Command::Safeguard(args)) => safeguard_commands::safeguard_command(args),
        Some(Command::AuditLog(args)) => audit_commands::audit_command(args),
        Some(Command::Watch(args)) => watch_commands::watch_command(args),
        Some(Command::Swarm(args)) => swarm_commands::swarm_command(args, cli.cwd.as_deref()),
        Some(Command::Team(args)) => team_commands::team_command(args),
        Some(Command::Env(args)) => env_commands::env_command(args),
        Some(Command::Container(args)) => with_runtime(container_commands::container_command(args)),
        Some(Command::Telemetry(args)) => telemetry_commands::telemetry_command(args),
        Some(Command::Bug(args)) => telemetry_commands::bug_command(args),
        Some(Command::Attach(args)) => attach_commands::attach_command(args),
        Some(Command::Review(args)) => with_runtime(review_command(args)),
        Some(Command::Checklist(args)) => checklist_commands::checklist_command(args),
        Some(Command::Db(args)) => db_commands::db_command(args),
        Some(Command::Approvals(args)) => approval_commands::approvals_command(args),
        Some(Command::FixLast(args)) => {
            with_runtime(fix_last_commands::fix_last_command(args, demo))
        }
        Some(Command::RecordLast(args)) => fix_last_commands::record_last_command(args),
        Some(Command::ShellHook { shell }) => fix_last_commands::shell_hook_command(&shell),
        Some(Command::Explain(args)) => with_runtime(explain_commands::explain_command(args, demo)),
        Some(Command::Testgen(args)) => with_runtime(testgen_commands::testgen_command(args, demo)),
        Some(Command::Test(args)) => with_runtime(test_commands::test_command(args)),
        Some(Command::Pr(args)) => pr_command(args, cli.cwd.clone()),
        Some(Command::Ci(args)) => ci_command(args, cli.cwd.clone()),
        Some(Command::Issue(args)) => with_runtime(issue_command(args, cli.cwd.clone())),
        Some(Command::Ship(args)) => with_runtime(ship_command(args, cli.cwd.clone())),
        Some(Command::Commit(args)) => commit_command(args, cli.cwd.clone()),
        Some(Command::Signing(args)) => signing_command(args, cli.cwd.clone()),
        Some(Command::Protect(args)) => protect_command(args, cli.cwd.clone()),
        Some(Command::Changelog(args)) => changelog_command(args, cli.cwd.clone()),
        Some(Command::Semver(args)) => semver_command(args, cli.cwd.clone()),
        Some(Command::Release(args)) => release_command(args, cli.cwd.clone()),
        Some(Command::Serve(args)) => with_runtime(serve_command(args, agent, demo)),
        Some(Command::Keys(args)) => keys_command(args),
        Some(Command::Artifacts(args)) => {
            artifact_commands::artifacts_command(args, cli.cwd.clone())
        }
        Some(Command::Docs(args)) => docs_commands::docs_command(args),
        Some(Command::Codemod(args)) => codemod_commands::codemod_command(args),
        Some(Command::Sync(args)) => sync_commands::sync_command(args),
        Some(Command::Workspace(args)) => workspace_commands::workspace_command(args),
        Some(Command::Tools(args)) => tools_commands::tools_command(args),
        Some(Command::Multi(args)) => multi_commands::multi_command(args),
        Some(Command::Update(args)) => with_runtime(update_command(args)),
        Some(Command::Config(args)) => config_command(args),
        Some(Command::Mcp(args)) => with_runtime(mcp_commands::mcp_command(args)),
        Some(Command::Local(args)) => with_runtime(local_commands::local_command(args)),
        Some(Command::Agent(args)) => agent_commands::agent_command(args),
        Some(Command::Snippets(args)) => snippet_commands::snippet_command(args),
        Some(Command::Http(args)) => http_commands::http_command(args),
        Some(Command::Notify(args)) => notify::notify_command(args),
        Some(Command::Doctor(args)) => {
            let (report, code) = doctor::run(args.fix);
            Output {
                stdout: report,
                stderr: String::new(),
                code,
            }
        }
        Some(Command::Completions { shell }) => {
            let mut buffer: Vec<u8> = Vec::new();
            let mut command = Cli::command();
            clap_complete::generate(shell, &mut command, "tipple", &mut buffer);
            Output::ok(String::from_utf8_lossy(&buffer).into_owned())
        }
        Some(Command::Man(args)) => man_command(args),
    }
}

pub fn enter_workspace(cwd: &Option<PathBuf>) -> Result<(), Output> {
    let Some(cwd) = cwd else {
        return Ok(());
    };
    if !cwd.is_dir() {
        return Err(Output::error(format!(
            "tipple: not a directory: {}",
            cwd.display()
        )));
    }
    std::env::set_current_dir(cwd).map_err(|err| {
        Output::error(format!(
            "tipple: cannot enter workspace {}: {err}",
            cwd.display()
        ))
    })
}

pub fn apply_theme_override(theme: &str) -> Result<String, Output> {
    let name = theme.trim().to_ascii_lowercase();
    let available = tipple_tui::theme::theme_names();
    if !available.contains(&name.as_str()) {
        return Err(Output::error(format!(
            "tipple: unknown theme: {theme} (available: {})",
            available.join(", ")
        )));
    }
    std::env::set_var("TIPPLE_TREE_THEME", &name);
    Ok(name)
}

pub fn run<I, T>(args: I) -> Output
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    match Cli::try_parse_from(args) {
        Ok(cli) => {
            if cli.demo {
                std::env::set_var("TIPPLETREE_DEMO", "1");
            }
            if cli.safe {
                std::env::set_var(tipple_config::SAFE_MODE_ENV, "1");
            }
            if let Some(theme) = &cli.theme {
                if let Err(output) = apply_theme_override(theme) {
                    return output;
                }
            }
            if !cli.version
                && cli.command.is_none()
                && !cli.interactive
                && io::stdout().is_terminal()
                && io::stdin().is_terminal()
            {
                setup_logging(cli.log_level.as_deref());
                if let Err(output) = enter_workspace(&cli.cwd) {
                    return output;
                }
                launch_tui()
            } else {
                execute(cli)
            }
        }
        Err(err) => {
            let code = err.exit_code();
            let rendered = err.render().to_string();
            if code == 0 {
                Output {
                    stdout: rendered,
                    stderr: String::new(),
                    code,
                }
            } else {
                Output {
                    stdout: String::new(),
                    stderr: rendered,
                    code,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_watch_reports_each_finished_job_once() {
        let mut state = JobWatchState::default();
        let running = tipple_jobs::JobRecord {
            id: "job-a".to_string(),
            command: "sleep 1".to_string(),
            cwd: "/tmp".to_string(),
            pid: 1,
            pid_start: None,
            started_at_ms: 0,
            ended_at_ms: None,
            status: tipple_jobs::JobStatus::Running,
            exit_code: None,
            log_path: "/tmp/job-a.log".to_string(),
        };
        assert!(state.observe(&[running.clone()]).is_empty());
        let mut done = running.clone();
        done.status = tipple_jobs::JobStatus::Exited;
        done.exit_code = Some(0);
        let finished = state.observe(&[done.clone()]);
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].0, "job job-a exited (code 0) · sleep 1");
        assert!(!finished[0].1);
        assert!(state.observe(&[done]).is_empty());
        let mut failed = running;
        failed.id = "job-b".to_string();
        state.observe(&[failed.clone()]);
        failed.status = tipple_jobs::JobStatus::Exited;
        failed.exit_code = Some(2);
        let failed_lines = state.observe(&[failed]);
        assert_eq!(failed_lines.len(), 1);
        assert!(failed_lines[0].1);
    }
    use tipple_config::ProviderConfig;
    use tipple_provider::ModelInfo;

    #[test]
    fn hotspots_flags_parse() {
        let cli = Cli::try_parse_from([
            "tipple", "hotspots", "--days", "30", "--limit", "5", "--json", "part",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Hotspots(args)) => {
                assert_eq!(args.days, 30);
                assert_eq!(args.limit, 5);
                assert!(args.json);
                assert_eq!(args.path, Some(PathBuf::from("part")));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn impact_flags_parse() {
        let cli =
            Cli::try_parse_from(["tipple", "impact", "src/a.rs", "src/b.rs", "--json"]).unwrap();
        match cli.command {
            Some(Command::Impact(args)) => {
                assert_eq!(
                    args.files,
                    vec!["src/a.rs".to_string(), "src/b.rs".to_string()]
                );
                assert!(args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
        let defaults = Cli::try_parse_from(["tipple", "impact"]).unwrap();
        match defaults.command {
            Some(Command::Impact(args)) => {
                assert!(args.files.is_empty());
                assert!(!args.json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn map_flags_parse() {
        let cli = Cli::try_parse_from([
            "tipple",
            "map",
            "--limit",
            "5",
            "--symbols",
            "2",
            "--json",
            "part/tools",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Map(args)) => {
                assert_eq!(args.limit, 5);
                assert_eq!(args.symbols, 2);
                assert!(args.json);
                assert_eq!(args.path, Some(PathBuf::from("part/tools")));
            }
            other => panic!("unexpected command: {other:?}"),
        }
        let defaults = Cli::try_parse_from(["tipple", "map"]).unwrap();
        match defaults.command {
            Some(Command::Map(args)) => {
                assert_eq!(args.limit, 30);
                assert_eq!(args.symbols, 8);
                assert!(!args.json);
                assert!(args.path.is_none());
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn read_only_session_flag_parses() {
        let cli = Cli::try_parse_from(["tipple", "run", "--read-only", "inspect"]).unwrap();
        match cli.command {
            Some(Command::Run(args)) => assert!(args.read_only),
            other => panic!("unexpected command: {other:?}"),
        }
        let cli = Cli::try_parse_from(["tipple", "chat", "--read-only"]).unwrap();
        match cli.command {
            Some(Command::Chat(args)) => assert!(args.read_only),
            other => panic!("unexpected command: {other:?}"),
        }
        let cli = Cli::try_parse_from(["tipple", "run", "inspect"]).unwrap();
        match cli.command {
            Some(Command::Run(args)) => assert!(!args.read_only),
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn image_flag_parses_repeatable_paths() {
        let cli = Cli::try_parse_from([
            "tipple", "run", "--image", "a.png", "--image", "b.jpg", "describe",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Run(args)) => {
                assert_eq!(args.images.len(), 2);
                assert_eq!(args.images[0], PathBuf::from("a.png"));
                assert_eq!(args.images[1], PathBuf::from("b.jpg"));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn long_session_flags_parse() {
        let cli = Cli::try_parse_from([
            "tipple",
            "run",
            "--long",
            "--start-at",
            "in 5m",
            "--min-duration",
            "60",
            "--max-duration",
            "3600",
            "--tick-secs",
            "5",
            "--check-in-secs",
            "300",
            "--turn-budget",
            "0.5",
            "--total-budget",
            "5",
            "--goal",
            "ship",
            "do work",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Run(args)) => {
                assert!(args.long);
                assert_eq!(args.start_at.as_deref(), Some("in 5m"));
                assert_eq!(args.min_duration, Some(60));
                assert_eq!(args.max_duration, Some(3600));
                assert_eq!(args.tick_secs, Some(5));
                assert_eq!(args.check_in_secs, Some(300));
                assert_eq!(args.turn_budget, Some(0.5));
                assert_eq!(args.total_budget, Some(5.0));
                assert_eq!(args.goal.as_deref(), Some("ship"));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn version_prints_name_and_version() {
        let output = run(["tipple", "--version"]);
        assert_eq!(output.code, 0);
        assert_eq!(
            output.stdout,
            format!("tipple {}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn short_version_flag_matches_long() {
        assert_eq!(
            run(["tipple", "-V"]).stdout,
            format!("tipple {}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn invoked_as_tt_keeps_behaviour() {
        let output = run(["tt", "--version"]);
        assert_eq!(output.code, 0);
        assert_eq!(
            output.stdout,
            format!("tipple {}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn bare_invocation_prints_splash() {
        let output = run(["tipple"]);
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("Tipple"));
        assert!(output.stdout.contains("protocol v"));
        assert!(output.stdout.contains("tipple --help"));
        assert!(!output.stdout.contains("placeholder"));
    }

    #[test]
    fn readme_lists_every_subcommand() {
        let readme =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md"))
                .unwrap();
        let command = Cli::command();
        let missing: Vec<&str> = command
            .get_subcommands()
            .filter(|sub| !sub.is_hide_set() && sub.get_name() != "help")
            .map(|sub| sub.get_name())
            .filter(|name| !readme.contains(&format!("tipple {name}")))
            .collect();
        assert!(
            missing.is_empty(),
            "README command table is missing: {}",
            missing.join(", ")
        );
    }

    #[test]
    fn help_lists_subcommands_and_run_flags() {
        let output = run(["tipple", "--help"]);
        assert_eq!(output.code, 0);
        for needle in [
            "run",
            "models",
            "auth",
            "sessions",
            "update",
            "config",
            "doctor",
            "completions",
        ] {
            assert!(output.stdout.contains(needle), "missing {needle}");
        }
        let run_help = run(["tipple", "run", "--help"]);
        assert_eq!(run_help.code, 0);
        for flag in [
            "--model",
            "--provider",
            "--cwd",
            "--max-turns",
            "--json",
            "--resume",
        ] {
            assert!(run_help.stdout.contains(flag), "missing {flag}");
        }
    }

    #[test]
    fn unknown_subcommand_reports_error_exit_code() {
        let output = run(["tipple", "frobnicate"]);
        assert_eq!(output.code, 2);
        assert!(output.stdout.is_empty());
        assert!(output.stderr.contains("frobnicate"));
    }

    #[test]
    fn unknown_flag_reports_error_exit_code() {
        let output = run(["tipple", "--nope"]);
        assert_eq!(output.code, 2);
        assert!(output.stderr.contains("--nope"));
    }

    #[test]
    fn unknown_session_format_reports_usage_exit_code() {
        let export = run([
            "tipple", "sessions", "export", "missing", "--format", "bogus",
        ]);
        assert_eq!(export.code, 2);
        assert!(export.stderr.contains("unknown format"));
        let import = run([
            "tipple",
            "sessions",
            "import",
            "missing.json",
            "--format",
            "bogus",
        ]);
        assert_eq!(import.code, 2);
        assert!(import.stderr.contains("unknown format"));
    }

    #[test]
    fn unknown_remote_target_reports_usage_exit_code() {
        let output = run(["tipple", "remote", "run", "--target", "bogus", "echo", "hi"]);
        assert_eq!(output.code, 2);
        assert!(output.stderr.contains("unknown target"));
        assert!(output.stdout.is_empty());
    }

    #[test]
    fn completions_generate_for_each_shell() {
        for shell in ["bash", "zsh", "fish"] {
            let output = run(["tipple", "completions", shell]);
            assert_eq!(output.code, 0);
            assert!(output.stdout.contains("tipple"));
        }
    }

    #[test]
    fn man_pages_cover_every_subcommand() {
        let root = Cli::command();
        let pages = man::pages(&root);
        let names: Vec<String> = pages.iter().map(|(name, _)| name.clone()).collect();
        for (name, page) in &pages {
            assert!(
                page.starts_with(&format!(".TH \"{}\" \"1\"", name.to_uppercase())),
                "bad header for {name}"
            );
            assert!(page.contains(".SH SYNOPSIS"), "missing synopsis for {name}");
            assert!(
                !page.contains("[OPTIONS] <COMMAND>\n\n"),
                "malformed page {name}"
            );
        }
        fn check(command: &clap::Command, prefix: Vec<String>, names: &[String]) {
            for sub in command.get_subcommands() {
                if sub.is_hide_set() {
                    continue;
                }
                let mut path = prefix.clone();
                path.push(sub.get_name().to_string());
                let page = man::page_name(&path);
                assert!(names.contains(&page), "missing man page for {page}");
                check(sub, path, names);
            }
        }
        check(&root, Vec::new(), &names);
    }

    #[test]
    fn man_command_prints_root_and_subcommand_pages() {
        let root = run(["tipple", "man"]);
        assert_eq!(root.code, 0);
        assert!(root.stdout.contains(".TH \"TIPPLE\" \"1\""));
        assert!(root.stdout.contains(".SH COMMANDS"));
        let run_page = run(["tipple", "man", "run"]);
        assert_eq!(run_page.code, 0);
        assert!(run_page.stdout.contains("\\-\\-model"));
        assert!(run_page.stdout.contains(".SH GLOBAL OPTIONS"));
        let nested = run(["tipple", "man", "sessions", "export"]);
        assert_eq!(nested.code, 0);
        assert!(nested.stdout.contains("TIPPLE-SESSIONS-EXPORT"));
        let unknown = run(["tipple", "man", "frobnicate"]);
        assert_eq!(unknown.code, 1);
        assert!(unknown.stderr.contains("unknown command"));
    }

    #[test]
    fn man_list_and_dir_write_pages() {
        let listed = run(["tipple", "man", "--list"]);
        assert_eq!(listed.code, 0);
        assert!(listed.stdout.contains("tipple-sessions-export"));
        let dir = std::env::temp_dir().join(format!("tipple-cli-man-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let written = run(["tipple", "man", "--dir", dir.to_str().unwrap()]);
        assert_eq!(written.code, 0);
        assert!(written.stdout.contains("tipple.1"));
        assert!(dir.join("tipple-run.1").is_file());
        let content = std::fs::read_to_string(dir.join("tipple-run.1")).unwrap();
        assert!(content.contains(".TH \"TIPPLE-RUN\" \"1\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_reports_path_and_defaults() {
        let config = Config::default();
        let report = format_config_report(Path::new("/tmp/conf.toml"), false, &config);
        assert!(report.contains("/tmp/conf.toml"));
        assert!(report.contains("defaults in use"));
        assert!(report.contains("theme: tippletree"));
        assert!(report.contains("default_provider: (unset)"));
        assert!(report.contains("tools.default: ask"));
        assert!(report.contains("providers: none configured"));
    }

    #[test]
    fn config_report_masks_credentials() {
        let mut config = Config::default();
        config.providers.insert(
            "anthropic".to_string(),
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: Some("sk-secret".to_string()),
                base_url: None,
            },
        );
        let report = format_config_report(Path::new("/tmp/conf.toml"), true, &config);
        assert!(report.contains("anthropic (key set)"));
        assert!(!report.contains("sk-secret"));
        assert!(report.contains("exists: yes"));
    }

    #[test]
    fn config_command_prints_toml_path() {
        let output = run(["tipple", "config"]);
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("config.toml"));
    }

    fn fake_catalogs() -> Vec<ProviderCatalog> {
        vec![
            ProviderCatalog {
                provider: "anthropic".to_string(),
                live: false,
                models: vec![
                    ModelInfo::new("claude-opus", "anthropic", 200_000),
                    ModelInfo::new("claude-sonnet", "anthropic", 200_000),
                ],
                error: None,
            },
            ProviderCatalog {
                provider: "openai".to_string(),
                live: true,
                models: vec![ModelInfo::new("gpt-5", "openai", 400_000)],
                error: None,
            },
        ]
    }

    #[test]
    fn models_listing_marks_the_default() {
        let catalogs = fake_catalogs();
        let text = format_models(&catalogs, Some("anthropic"), Some("claude-sonnet"), None);
        assert!(text.contains("anthropic\n"));
        assert!(text.contains("  * claude-sonnet"));
        assert!(text.contains("   claude-opus"));
        assert!(text.contains("openai (live)"));
        assert!(text.contains("200k ctx"));
    }

    #[test]
    fn models_listing_filters_by_provider() {
        let catalogs = fake_catalogs();
        let text = format_models(
            &catalogs,
            Some("anthropic"),
            Some("claude-sonnet"),
            Some("openai"),
        );
        assert!(text.contains("gpt-5"));
        assert!(!text.contains("claude-sonnet"));
        let missing = format_models(&catalogs, None, None, Some("nope"));
        assert!(missing.contains("no models known for provider: nope"));
    }

    #[test]
    fn unknown_provider_filter_is_an_error() {
        let output = run(["tipple", "models", "nonexistent"]);
        assert_eq!(output.code, 2);
        assert!(output.stderr.contains("unknown provider"));
    }

    #[test]
    fn model_roles_listing_shows_config_and_fallbacks() {
        let mut config = Config::default();
        config.roles.coder.model = Some("claude-sonnet-4-5".to_string());
        config.roles.coder.provider = Some("anthropic".to_string());
        config.roles.coder.reasoning_effort = Some("medium".to_string());
        config
            .roles
            .coder
            .fallback
            .push(tipple_config::ModelRouteConfig {
                model: "gpt-5-mini".to_string(),
                provider: Some("openai".to_string()),
                reasoning_effort: None,
            });
        config.roles.subagent.model = Some("claude-haiku-4-5".to_string());
        config.roles.subagent.provider = Some("anthropic".to_string());
        let text = format_model_roles(
            &config,
            "anthropic",
            "claude-opus-4-1",
            &["anthropic".to_string(), "openai".to_string()],
        );
        assert!(text.contains("planner"));
        assert!(text.contains("anthropic/claude-sonnet-4-5 · reasoning medium"));
        assert!(text.contains("fallback: openai/gpt-5-mini"));
        assert!(text.contains("anthropic/claude-haiku-4-5"));
        assert!(text.contains("cost-aware default"));
    }

    #[test]
    fn models_command_lists_static_catalog() {
        let output = run(["tipple", "models", "anthropic"]);
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("claude-sonnet-4-5"));
        assert!(!output.stdout.contains("gpt-5"));
    }

    #[test]
    fn auth_status_reports_config_env_and_unset() {
        let mut config = Config::default();
        config.providers.insert(
            "anthropic".to_string(),
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: Some("sk-config".to_string()),
                base_url: None,
            },
        );
        let store = tipple_config::FileStore::new(
            std::env::temp_dir().join(format!("tipple-auth-status-{}.toml", std::process::id())),
        );
        let rows = auth_status_rows(
            &config,
            &|key| {
                if key == "OPENAI_API_KEY" {
                    Some("sk-env".to_string())
                } else {
                    None
                }
            },
            &store,
        );
        let find = |name: &str| {
            rows.iter()
                .find(|(provider, _)| provider == name)
                .map(|(_, source)| source.clone())
                .unwrap()
        };
        assert!(find("anthropic").starts_with("config"));
        assert!(find("openai").starts_with("env (OPENAI_API_KEY)"));
        assert_eq!(find("groq"), "not set");
        assert_eq!(find("ollama"), "not required (local server)");
        assert_eq!(find("llamacpp"), "not required (local server)");
        let text = format_auth_status(&rows);
        assert!(text.contains("anthropic"));
    }

    #[test]
    fn auth_status_shows_secret_manager_references() {
        let mut config = Config::default();
        config.secrets = tipple_config::SecretsConfig {
            provider: "auto".to_string(),
            refs: std::collections::BTreeMap::from([
                (
                    "anthropic".to_string(),
                    "op://Private/Anthropic/credential".to_string(),
                ),
                ("groq".to_string(), "bw:groq-key".to_string()),
            ]),
        };
        let store = tipple_config::FileStore::new(
            std::env::temp_dir().join(format!("tipple-auth-manager-{}.toml", std::process::id())),
        );
        let rows = auth_status_rows(&config, &|_| None, &store);
        let find = |name: &str| {
            rows.iter()
                .find(|(provider, _)| provider == name)
                .map(|(_, source)| source.clone())
                .unwrap()
        };
        assert_eq!(
            find("anthropic"),
            "1password (op://Private/Anthropic/credential)"
        );
        assert_eq!(find("groq"), "bitwarden (bw:groq-key)");
        assert_eq!(find("openai"), "not set");
        let mut disabled = config.clone();
        disabled.secrets.provider = "off".to_string();
        let rows = auth_status_rows(&disabled, &|_| None, &store);
        let find = |name: &str| {
            rows.iter()
                .find(|(provider, _)| provider == name)
                .map(|(_, source)| source.clone())
                .unwrap()
        };
        assert_eq!(find("anthropic"), "not set");
        assert!(!secret_reference_active(&config.secrets, "not-a-reference"));
    }

    #[test]
    fn auth_status_command_runs() {
        let output = run(["tipple", "auth", "status"]);
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("anthropic"));
    }

    #[test]
    fn auth_set_rejects_empty_key() {
        let output = run(["tipple", "auth", "set", "anthropic", "   "]);
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("empty"));
    }

    #[test]
    fn friendly_error_output_maps_exit_codes_and_verbose_detail() {
        let output = friendly_error_output(
            "provider rate limit: too many requests",
            Some("openai"),
            false,
        );
        assert_eq!(output.code, 4);
        assert!(output.stderr.contains("rate limiting"));
        assert!(output.stderr.contains("retry"));
        assert_eq!(output.stderr.lines().count(), 1);
        let verbose = friendly_error_output(
            "provider authentication error: 401 Unauthorized",
            Some("anthropic"),
            true,
        );
        assert_eq!(verbose.code, 3);
        assert!(verbose.stderr.contains("rejected the API key"));
        assert!(verbose
            .stderr
            .contains("detail: provider authentication error"));
    }

    #[test]
    fn sessions_rm_parses_and_reports_unknown_ids() {
        match Cli::try_parse_from(["tipple", "sessions", "rm", "abc123"])
            .unwrap()
            .command
        {
            Some(Command::Sessions(args)) => match args.action {
                Some(SessionsAction::Rm { id }) => assert_eq!(id, "abc123"),
                _ => panic!("expected rm"),
            },
            _ => panic!("expected sessions"),
        }
        let missing = run(["tipple", "sessions", "rm", "missing-session-id"]);
        assert_eq!(missing.code, 1);
        assert!(missing.stdout.is_empty());
        assert!(
            missing
                .stderr
                .contains("session not found: missing-session-id"),
            "{}",
            missing.stderr
        );
    }

    #[test]
    fn run_rewind_requires_resume() {
        let output = run(["tipple", "run", "--rewind", "1", "hello"]);
        assert_eq!(output.code, 2);
        assert!(output.stderr.contains("--rewind requires --resume"));
    }

    #[test]
    fn run_without_prompt_is_an_error() {
        let output = run(["tipple", "run"]);
        assert_eq!(output.code, 2);
        assert!(output.stderr.contains("requires a prompt"));
    }

    #[test]
    fn sessions_and_update_help_still_parse() {
        assert_eq!(run(["tipple", "sessions"]).code, 0);
        let update = run(["tipple", "update", "--help"]);
        assert_eq!(update.code, 0);
        assert!(update.stdout.contains("--check-only"));
    }

    #[test]
    fn sessions_listing_formats_rows() {
        let summaries = vec![tipple_session::SessionSummary {
            id: "abc123".to_string(),
            created_at: 1_700_000_000_000,
            updated_at: 1_700_000_000_000,
            cwd: "/tmp/project".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            parent_id: None,
            origin_id: None,
            label: None,
            title: None,
            tags: Vec::new(),
            pinned: false,
            folder: None,
            message_count: 4,
        }];
        let text = format_sessions(&summaries);
        assert!(text.contains("abc123"));
        assert!(text.contains("claude-sonnet-4-5"));
        assert!(text.contains("4 msgs"));
        assert!(text.contains("/tmp/project"));
        let empty = format_sessions(&[]);
        assert!(empty.contains("no saved sessions"));
        assert!(empty.contains("tipple chat"));
        assert!(empty.contains("tipple run"));
    }

    #[test]
    fn empty_model_catalog_points_at_auth_set() {
        let text = format_models(&[], None, None, None);
        assert!(text.contains("no models available"));
        assert!(text.contains("tipple auth set"));
        let filtered = format_models(&[], None, None, Some("missing"));
        assert!(filtered.contains("no models known for provider: missing"));
    }

    #[test]
    fn skipped_sessions_warn_with_the_session_id() {
        let skipped = vec![tipple_session::SkippedSession {
            id: "brokenmeta".to_string(),
            reason: "session brokenmeta is missing metadata".to_string(),
        }];
        let warning = skipped_session_warnings(&skipped);
        assert!(warning.starts_with("warning: skipped unreadable session brokenmeta: "));
        assert!(warning.contains("missing metadata"));
        assert!(warning.ends_with('\n'));
        assert!(skipped_session_warnings(&[]).is_empty());
    }

    #[test]
    fn run_resume_flag_parses() {
        let cli = Cli::try_parse_from(["tipple", "run", "hello", "--resume", "abc"]);
        match cli {
            Ok(parsed) => match parsed.command {
                Some(Command::Run(args)) => assert_eq!(args.resume.as_deref(), Some("abc")),
                _ => panic!("expected run"),
            },
            Err(err) => panic!("parse failed: {err}"),
        }
    }

    #[test]
    fn doctor_command_runs_and_reports() {
        let output = run(["tipple", "doctor"]);
        assert!(output.stdout.contains("tipple doctor"));
        assert!(output.stdout.contains("state dir"));
        assert!(output.code == 0 || output.code == 1);
        let cli = Cli::try_parse_from(["tipple", "doctor", "--fix"]).expect("parse doctor fix");
        assert!(matches!(cli.command, Some(Command::Doctor(args)) if args.fix));
    }

    #[test]
    fn keys_listing_formats_actions_and_remaps() {
        let keymap = tipple_tui::keymap::Keymap::default();
        let text = format_keys(&keymap);
        assert!(text.contains("quit"));
        assert!(text.contains("ctrl+c"));
        assert!(text.contains("new_tab"));
        assert!(text.contains("ctrl+t"));
        let mut overrides = std::collections::BTreeMap::new();
        overrides.insert("quit".to_string(), "ctrl+q".to_string());
        let remapped = tipple_tui::keymap::Keymap::from_config(&overrides);
        let text = format_keys(&remapped);
        assert!(text.contains("ctrl+q"));
    }

    #[test]
    fn keys_preset_list_shows_presets() {
        let output = run(["tipple", "keys", "preset", "list"]);
        assert_eq!(output.code, 0);
        for preset in ["vim", "emacs", "chrome"] {
            assert!(output.stdout.contains(preset), "missing {preset}");
        }
        let none = run(["tipple", "keys", "preset"]);
        assert_eq!(none.code, 0);
        assert!(none.stdout.contains("emacs"));
    }

    #[test]
    fn command_factory_has_expected_names() {
        let command = Cli::command();
        let names: Vec<&str> = command.get_subcommands().map(|s| s.get_name()).collect();
        for expected in [
            "run",
            "models",
            "auth",
            "sessions",
            "update",
            "config",
            "doctor",
            "hooks",
            "undo",
            "skills",
            "completions",
        ] {
            assert!(names.contains(&expected));
        }
    }

    #[test]
    fn hooks_list_parses_and_formats_rows() {
        let output = run(["tipple", "hooks", "list"]);
        assert_eq!(output.code, 0);
        assert!(
            output.stdout.contains("pre_tool_use")
                || output.stdout.contains("no hooks configured")
                || output.stdout.contains("session_start")
                || output.stdout.contains("user_prompt_submit")
                || output.stdout.contains("post_tool_use")
                || output.stdout.contains("agent_stop")
        );
        let entries = vec![
            tipple_config::HookEntry {
                event: tipple_config::HookEvent::PreToolUse,
                matcher: "write*".to_string(),
                command: "echo deny".to_string(),
                timeout: 2000,
            },
            tipple_config::HookEntry {
                event: tipple_config::HookEvent::AgentStop,
                matcher: String::new(),
                command: "notify-send done".to_string(),
                timeout: 500,
            },
        ];
        let text = format_hooks(&entries);
        assert!(text.contains("pre_tool_use"));
        assert!(text.contains("write*"));
        assert!(text.contains("2000ms"));
        assert!(text.contains("echo deny"));
        assert!(text.contains("agent_stop"));
        assert!(text.contains("  500ms"));
        assert!(format_hooks(&[]).contains("no hooks configured"));
    }

    #[test]
    fn session_listing_shows_pins_tags_and_folders_and_filters() {
        let summaries = vec![
            tipple_session::SessionSummary {
                id: "aaa".to_string(),
                created_at: 1,
                updated_at: 2,
                cwd: "/repo".to_string(),
                model: "m".to_string(),
                parent_id: None,
                origin_id: None,
                label: None,
                title: Some("Fix compile".to_string()),
                tags: vec!["bug".to_string(), "ui".to_string()],
                pinned: true,
                folder: Some("release".to_string()),
                message_count: 3,
            },
            tipple_session::SessionSummary {
                id: "bbb".to_string(),
                created_at: 1,
                updated_at: 3,
                cwd: "/repo".to_string(),
                model: "m".to_string(),
                parent_id: None,
                origin_id: None,
                label: None,
                title: None,
                tags: vec!["ui".to_string()],
                pinned: false,
                folder: None,
                message_count: 1,
            },
        ];
        let text = format_sessions(&summaries);
        assert!(text.contains("* Fix compile  aaa"));
        assert!(text.contains("[release]"));
        assert!(text.contains("#bug #ui"));
        let pinned = filter_sessions(summaries.clone(), &[], None, false, None, true);
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].id, "aaa");
        let tagged = filter_sessions(
            summaries.clone(),
            &["#bug".to_string()],
            None,
            false,
            None,
            false,
        );
        assert_eq!(tagged.len(), 1);
        let foldered = filter_sessions(summaries.clone(), &[], Some("release"), false, None, false);
        assert_eq!(foldered.len(), 1);
        let unfiled = filter_sessions(summaries.clone(), &[], None, true, None, false);
        assert_eq!(unfiled.len(), 1);
        assert_eq!(unfiled[0].id, "bbb");
        let by_title = filter_sessions(summaries.clone(), &[], None, false, Some("COMPILE"), false);
        assert_eq!(by_title.len(), 1);
        assert_eq!(by_title[0].id, "aaa");
        let by_tag = filter_sessions(summaries.clone(), &[], None, false, Some("ui"), false);
        assert_eq!(by_tag.len(), 2);
        let by_id = filter_sessions(summaries.clone(), &[], None, false, Some("bbb"), false);
        assert_eq!(by_id.len(), 1);
        assert_eq!(by_id[0].id, "bbb");
        let ui = filter_sessions(summaries, &["ui".to_string()], None, false, None, false);
        assert_eq!(ui.len(), 2);
    }

    #[test]
    fn session_folders_are_counted_and_sorted_by_size() {
        let make = |id: &str, folder: Option<&str>| tipple_session::SessionSummary {
            id: id.to_string(),
            created_at: 1,
            updated_at: 2,
            cwd: "/repo".to_string(),
            model: "m".to_string(),
            parent_id: None,
            origin_id: None,
            label: None,
            title: None,
            tags: Vec::new(),
            pinned: false,
            folder: folder.map(str::to_string),
            message_count: 1,
        };
        let summaries = vec![
            make("a", Some("release")),
            make("b", Some("ui")),
            make("c", Some("ui")),
            make("d", None),
            make("e", Some("   ")),
        ];
        let (folders, unfiled) = summarize_session_folders(&summaries);
        assert_eq!(
            folders,
            vec![("ui".to_string(), 2), ("release".to_string(), 1)]
        );
        assert_eq!(unfiled, 2);
        let text = format_session_folders(&folders, unfiled);
        assert!(text.contains("ui"), "{text}");
        assert!(text.contains("2 sessions"), "{text}");
        assert!(text.contains("unfiled"), "{text}");
        assert!(
            format_session_folders(&[], 0).contains("no session folders yet"),
            "empty listing"
        );
    }

    #[test]
    fn search_results_keep_only_sessions_that_pass_the_list_filters() {
        let results = vec![
            tipple_session::SessionSearchResult {
                session_id: "aaa".to_string(),
                title: Some("Fix compile".to_string()),
                last_used: 2,
                snippet: "compile".to_string(),
                message_index: 0,
                score: 1.0,
            },
            tipple_session::SessionSearchResult {
                session_id: "bbb".to_string(),
                title: None,
                last_used: 3,
                snippet: "compile".to_string(),
                message_index: 0,
                score: 0.5,
            },
        ];
        let allowed: std::collections::HashSet<String> =
            std::collections::HashSet::from(["bbb".to_string()]);
        let narrowed = narrow_search_results(results.clone(), Some(allowed));
        assert_eq!(narrowed.len(), 1);
        assert_eq!(narrowed[0].session_id, "bbb");
        assert_eq!(narrow_search_results(results, None).len(), 2);
    }

    #[test]
    fn session_titles_render_before_the_id_when_present() {
        let untitled = vec![tipple_session::SessionSummary {
            id: "abc123".to_string(),
            created_at: 1_700_000_000_000,
            updated_at: 1_700_000_000_000,
            cwd: "/tmp/project".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            parent_id: None,
            origin_id: None,
            label: None,
            title: None,
            tags: Vec::new(),
            pinned: false,
            folder: None,
            message_count: 4,
        }];
        assert!(format_sessions(&untitled).starts_with("abc123"));
        let titled = vec![tipple_session::SessionSummary {
            title: Some("Fix compile".to_string()),
            ..untitled[0].clone()
        }];
        let text = format_sessions(&titled);
        assert!(text.starts_with("Fix compile  abc123"));
        assert!(text.contains("claude-sonnet-4-5"));
        let blank = vec![tipple_session::SessionSummary {
            title: Some("   ".to_string()),
            ..untitled[0].clone()
        }];
        assert!(format_sessions(&blank).starts_with("abc123"));
    }

    #[test]
    fn agent_flag_parses_before_and_after_the_subcommand() {
        let before = Cli::try_parse_from(["tipple", "--agent", "plan", "run", "hello"])
            .expect("parse before");
        assert_eq!(before.agent.as_deref(), Some("plan"));
        let after = Cli::try_parse_from(["tipple", "run", "--agent", "explore", "hello"])
            .expect("parse after");
        assert_eq!(after.agent.as_deref(), Some("explore"));
        let none = Cli::try_parse_from(["tipple", "run", "hello"]).expect("parse none");
        assert!(none.agent.is_none());
    }

    #[test]
    fn unknown_agent_fails_before_provider_resolution() {
        let output = run(["tipple", "run", "--agent", "missing-agent", "hello"]);
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("unknown agent: missing-agent"));
    }

    #[test]
    fn demo_flag_parses_globally_and_for_run() {
        let top = Cli::try_parse_from(["tipple", "--demo"]).expect("parse top level demo");
        assert!(top.demo);
        let run =
            Cli::try_parse_from(["tipple", "run", "--demo", "hello"]).expect("parse run demo");
        assert!(run.demo);
        let plain = Cli::try_parse_from(["tipple", "run", "hello"]).expect("parse plain");
        assert!(!plain.demo);
    }

    #[test]
    fn theme_flag_parses_and_rejects_unknown_names() {
        let cli = Cli::try_parse_from(["tipple", "--theme", "forest"]).expect("parse theme");
        assert_eq!(cli.theme.as_deref(), Some("forest"));
        let none = Cli::try_parse_from(["tipple"]).expect("parse none");
        assert!(none.theme.is_none());
        let output = run(["tipple", "--theme", "neon-pink"]);
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("unknown theme: neon-pink"));
        assert!(output.stderr.contains("dark"));
    }

    #[test]
    fn undo_args_parse_and_checkpoint_formats_read_well() {
        let cli = Cli::try_parse_from(["tipple", "undo", "--all", "--session", "abc"])
            .expect("parse undo");
        match cli.command {
            Some(Command::Undo(args)) => {
                assert!(args.all);
                assert!(!args.list);
                assert_eq!(args.session.as_deref(), Some("abc"));
            }
            _ => panic!("expected undo"),
        }
        let list = Cli::try_parse_from(["tipple", "undo", "--list"]).expect("parse undo list");
        match list.command {
            Some(Command::Undo(args)) => assert!(args.list),
            _ => panic!("expected undo list"),
        }
        let record = tipple_tools::CheckpointRecord {
            id: 2,
            session: "abc".to_string(),
            tool_call_id: "call_1".to_string(),
            tool: "write".to_string(),
            path: "/tmp/demo.txt".to_string(),
            timestamp: 1_700_000_000_000,
            existed: false,
            prior_content: None,
        };
        let listing = format_checkpoints(&[record.clone()]);
        assert!(listing.contains("#2"));
        assert!(listing.contains("write"));
        assert!(listing.contains("/tmp/demo.txt"));
        assert!(listing.contains("removes created file"));
        assert!(format_checkpoints(&[]).contains("no checkpoints"));
        assert!(format_undo(&[record]).contains("removed /tmp/demo.txt (#2)"));
        assert!(format_undo(&[]).contains("nothing reverted"));
    }

    #[test]
    fn rewind_args_parse_and_turn_rows_format() {
        let cli = Cli::try_parse_from(["tipple", "rewind", "--turn", "2", "--session", "abc"])
            .expect("parse rewind");
        match cli.command {
            Some(Command::Rewind(args)) => {
                assert_eq!(args.turn, Some(2));
                assert_eq!(args.session.as_deref(), Some("abc"));
                assert!(!args.list);
                assert!(!args.no_files);
            }
            _ => panic!("expected rewind"),
        }
        let list = Cli::try_parse_from(["tipple", "rewind", "--list", "--no-files"])
            .expect("parse rewind list");
        match list.command {
            Some(Command::Rewind(args)) => {
                assert!(args.list);
                assert!(args.no_files);
            }
            _ => panic!("expected rewind list"),
        }
        let turns = vec![tipple_session::SessionTurn {
            index: 1,
            ts: 1_700_000_000_000,
            preview: "fix parser".to_string(),
            messages: 3,
        }];
        let formatted = format_turns(&turns);
        assert!(formatted.contains("1  "));
        assert!(formatted.contains("3 msgs"));
        assert!(formatted.contains("fix parser"));
        assert!(format_turns(&[]).contains("no turns"));
    }

    #[test]
    fn revert_args_parse_and_message_rows_format() {
        let cli = Cli::try_parse_from(["tipple", "revert", "--message", "2", "--session", "abc"])
            .expect("parse revert");
        match cli.command {
            Some(Command::Revert(args)) => {
                assert_eq!(args.message, Some(2));
                assert_eq!(args.session.as_deref(), Some("abc"));
                assert!(!args.list);
                assert!(!args.no_files);
            }
            _ => panic!("expected revert"),
        }
        let list = Cli::try_parse_from(["tipple", "revert", "--list", "--no-files"])
            .expect("parse revert list");
        match list.command {
            Some(Command::Revert(args)) => {
                assert!(args.list);
                assert!(args.no_files);
                assert_eq!(args.message, None);
            }
            _ => panic!("expected revert list"),
        }
        let messages = vec![
            tipple_session::SessionMessage {
                index: 1,
                ts: 1_700_000_000_000,
                role: tipple_provider::Role::User,
                preview: "fix parser".to_string(),
            },
            tipple_session::SessionMessage {
                index: 2,
                ts: 1_700_000_001_000,
                role: tipple_provider::Role::Assistant,
                preview: "patched it".to_string(),
            },
        ];
        let formatted = format_messages(&messages);
        assert!(formatted.contains("1  "));
        assert!(formatted.contains("user"));
        assert!(formatted.contains("fix parser"));
        assert!(formatted.contains("assistant"));
        assert!(formatted.contains("patched it"));
        assert!(format_messages(&[]).contains("no messages"));
    }

    #[test]
    fn skills_args_parse_and_formats_list_rows() {
        let parsed = Cli::try_parse_from(["tipple", "skills", "show", "reviewer"])
            .expect("parse skills show");
        match parsed.command {
            Some(Command::Skills(args)) => match args.action {
                Some(SkillsAction::Show { name }) => assert_eq!(name, "reviewer"),
                _ => panic!("expected skills show"),
            },
            _ => panic!("expected skills"),
        }
        let list = Cli::try_parse_from(["tipple", "skills"]).expect("parse skills");
        match list.command {
            Some(Command::Skills(args)) => assert!(args.action.is_none()),
            _ => panic!("expected skills list"),
        }
        let project_dir = Path::new("/repo/.tippletree/skills");
        let skills = vec![
            tipple_config::SkillDefinition {
                name: "reviewer".to_string(),
                description: "Review a diff".to_string(),
                instructions: "Check the diff".to_string(),
                source: project_dir.join("reviewer/SKILL.md"),
            },
            tipple_config::SkillDefinition {
                name: "deploy".to_string(),
                description: "Ship a release".to_string(),
                instructions: "Run the release".to_string(),
                source: Path::new("/home/u/.config/tippletree/skills/deploy/SKILL.md")
                    .to_path_buf(),
            },
        ];
        let text = format_skills(&skills, project_dir);
        assert!(text.contains("reviewer  Review a diff"));
        assert!(text.contains("[project]"));
        assert!(text.contains("deploy  Ship a release"));
        assert!(text.contains("[user]"));
        assert!(format_skills(&[], project_dir).contains("no skills loaded"));
    }

    #[test]
    fn pr_narrative_args_parse() {
        match Cli::try_parse_from([
            "tipple",
            "pr",
            "narrative",
            "--base",
            "main",
            "--issue",
            "TIP-13",
            "--verify",
            "cargo test --workspace",
            "--json",
        ])
        .expect("parse pr narrative")
        .command
        {
            Some(Command::Pr(args)) => match args.action {
                Some(PrAction::Narrative(narrative)) => {
                    assert_eq!(narrative.base.as_deref(), Some("main"));
                    assert_eq!(narrative.issue.as_deref(), Some("TIP-13"));
                    assert_eq!(narrative.verification, vec!["cargo test --workspace"]);
                    assert!(narrative.json);
                }
                _ => panic!("expected pr narrative"),
            },
            _ => panic!("expected pr"),
        }
    }

    #[test]
    fn pr_command_and_run_pr_flag_parse() {
        match Cli::try_parse_from([
            "tipple",
            "pr",
            "create",
            "--title",
            "Add cache tests",
            "--body",
            "body text",
            "--branch",
            "feature/cache",
            "--base",
            "main",
            "--draft",
            "--label",
            "enhancement",
            "--label",
            "tests",
            "--issue",
            "42",
            "--message",
            "Added for cache tests",
            "--verify",
            "cargo test --workspace",
            "--json",
        ])
        .expect("parse pr create")
        .command
        {
            Some(Command::Pr(args)) => match args.action {
                Some(PrAction::Create(create)) => {
                    assert_eq!(create.title.as_deref(), Some("Add cache tests"));
                    assert_eq!(create.body.as_deref(), Some("body text"));
                    assert_eq!(create.branch.as_deref(), Some("feature/cache"));
                    assert_eq!(create.base.as_deref(), Some("main"));
                    assert!(create.draft);
                    assert_eq!(create.labels, vec!["enhancement", "tests"]);
                    assert_eq!(create.issue.as_deref(), Some("42"));
                    assert_eq!(create.message.as_deref(), Some("Added for cache tests"));
                    assert_eq!(create.verification, vec!["cargo test --workspace"]);
                    assert!(create.json);
                }
                _ => panic!("expected pr create"),
            },
            _ => panic!("expected pr"),
        }
        match Cli::try_parse_from(["tipple", "pr", "--draft"])
            .expect("parse pr flat")
            .command
        {
            Some(Command::Pr(args)) => {
                assert!(args.action.is_none());
                assert!(args.create.draft);
            }
            _ => panic!("expected pr"),
        }
        match Cli::try_parse_from(["tipple", "run", "--pr", "fix", "the", "build"])
            .expect("parse run --pr")
            .command
        {
            Some(Command::Run(args)) => assert!(args.pr),
            _ => panic!("expected run"),
        }
        match Cli::try_parse_from([
            "tipple",
            "ci",
            "watch",
            "7",
            "--once",
            "--no-fix",
            "--interval",
            "5",
            "--max-attempts",
            "4",
            "--repo",
            "acme/demo",
            "--json",
        ])
        .expect("parse ci watch")
        .command
        {
            Some(Command::Ci(args)) => match args.action {
                CiAction::Watch(watch) => {
                    assert_eq!(watch.number, 7);
                    assert!(watch.once);
                    assert!(watch.no_fix);
                    assert_eq!(watch.interval, Some(5));
                    assert_eq!(watch.max_attempts, Some(4));
                    assert_eq!(watch.repo.as_deref(), Some("acme/demo"));
                    assert!(watch.json);
                }
            },
            _ => panic!("expected ci"),
        }
        match Cli::try_parse_from([
            "tipple",
            "pr",
            "review",
            "42",
            "--dry-run",
            "--max-comments",
            "5",
            "--repo",
            "acme/demo",
            "--json",
        ])
        .expect("parse pr review")
        .command
        {
            Some(Command::Pr(args)) => match args.action {
                Some(PrAction::Review(review)) => {
                    assert_eq!(review.number, 42);
                    assert!(review.dry_run);
                    assert!(!review.apply);
                    assert_eq!(review.max_comments, Some(5));
                    assert_eq!(review.repo.as_deref(), Some("acme/demo"));
                    assert!(review.json);
                }
                _ => panic!("expected pr review"),
            },
            _ => panic!("expected pr"),
        }
    }

    #[test]
    fn signing_and_protect_commands_parse() {
        match Cli::try_parse_from(["tipple", "signing", "setup", "--format", "ssh", "--json"])
            .expect("parse signing setup")
            .command
        {
            Some(Command::Signing(args)) => match args.action {
                Some(SigningAction::Setup { format, json, .. }) => {
                    assert_eq!(format, "ssh");
                    assert!(json);
                }
                _ => panic!("expected signing setup"),
            },
            _ => panic!("expected signing"),
        }
        match Cli::try_parse_from(["tipple", "signing"])
            .expect("parse signing")
            .command
        {
            Some(Command::Signing(args)) => assert!(args.action.is_none()),
            _ => panic!("expected signing"),
        }
        match Cli::try_parse_from(["tipple", "protect", "main", "--repo", "acme/demo"])
            .expect("parse protect")
            .command
        {
            Some(Command::Protect(args)) => {
                assert_eq!(args.branch.as_deref(), Some("main"));
                assert_eq!(args.repo.as_deref(), Some("acme/demo"));
            }
            _ => panic!("expected protect"),
        }
    }

    #[test]
    fn commit_commands_parse() {
        match Cli::try_parse_from([
            "tipple",
            "commit",
            "--all",
            "--allow-secrets",
            "-m",
            "fix parser",
            "--json",
        ])
        .expect("parse commit")
        .command
        {
            Some(Command::Commit(args)) => {
                assert!(args.all);
                assert!(args.allow_secrets);
                assert_eq!(args.message.as_deref(), Some("fix parser"));
                assert!(args.json);
                assert!(!args.scan_only);
            }
            _ => panic!("expected commit"),
        }
        match Cli::try_parse_from(["tipple", "commit", "--scan-only"])
            .expect("parse commit scan")
            .command
        {
            Some(Command::Commit(args)) => assert!(args.scan_only),
            _ => panic!("expected commit"),
        }
    }

    #[test]
    fn changelog_commands_parse() {
        match Cli::try_parse_from([
            "tipple",
            "changelog",
            "--from",
            "v0.1.0",
            "--version",
            "0.2.0",
            "--date",
            "2027-01-01",
            "--write",
            "--json",
        ])
        .expect("parse changelog")
        .command
        {
            Some(Command::Changelog(args)) => {
                assert_eq!(args.from.as_deref(), Some("v0.1.0"));
                assert_eq!(args.version.as_deref(), Some("0.2.0"));
                assert_eq!(args.date.as_deref(), Some("2027-01-01"));
                assert!(args.write);
                assert!(args.json);
                assert!(!args.include_merges);
                assert!(args.output.is_none());
            }
            _ => panic!("expected changelog"),
        }
        match Cli::try_parse_from([
            "tipple",
            "changelog",
            "--include-merges",
            "--output",
            "out.md",
        ])
        .expect("parse changelog output")
        .command
        {
            Some(Command::Changelog(args)) => {
                assert!(args.include_merges);
                assert_eq!(args.output.as_deref(), Some(Path::new("out.md")));
                assert!(!args.write);
            }
            _ => panic!("expected changelog"),
        }
    }

    #[test]
    fn ship_commands_parse() {
        match Cli::try_parse_from([
            "tipple",
            "ship",
            "42",
            "--test-command",
            "cargo test -p tipple-core",
            "--draft",
            "--json",
        ])
        .expect("parse ship")
        .command
        {
            Some(Command::Ship(args)) => {
                assert_eq!(args.issue.as_deref(), Some("42"));
                assert_eq!(
                    args.test_command.as_deref(),
                    Some("cargo test -p tipple-core")
                );
                assert!(args.draft);
                assert!(args.json);
                assert!(!args.pick);
                assert!(!args.no_pr);
            }
            _ => panic!("expected ship"),
        }
        match Cli::try_parse_from(["tipple", "ship", "--pick", "--label", "bug", "--plan-only"])
            .expect("parse ship pick")
            .command
        {
            Some(Command::Ship(args)) => {
                assert!(args.pick);
                assert_eq!(args.label.as_deref(), Some("bug"));
                assert!(args.plan_only);
                assert!(args.issue.is_none());
            }
            _ => panic!("expected ship"),
        }
    }

    #[test]
    fn semver_commands_parse() {
        match Cli::try_parse_from(["tipple", "semver", "--base", "v0.1.0", "--json"])
            .expect("parse semver")
            .command
        {
            Some(Command::Semver(args)) => {
                assert_eq!(args.base.as_deref(), Some("v0.1.0"));
                assert!(args.head.is_none());
                assert!(args.json);
            }
            _ => panic!("expected semver"),
        }
    }

    #[test]
    fn release_commands_parse() {
        match Cli::try_parse_from([
            "tipple",
            "release",
            "--bump",
            "minor",
            "--date",
            "2027-01-01",
            "--notes-file",
            "notes.md",
            "--apply",
            "--json",
        ])
        .expect("parse release")
        .command
        {
            Some(Command::Release(args)) => {
                assert_eq!(args.bump.as_deref(), Some("minor"));
                assert_eq!(args.date.as_deref(), Some("2027-01-01"));
                assert_eq!(args.notes_file.as_deref(), Some(Path::new("notes.md")));
                assert!(args.apply);
                assert!(args.json);
                assert!(!args.no_commit);
            }
            _ => panic!("expected release"),
        }
        match Cli::try_parse_from(["tipple", "release", "--version", "0.4.0", "--no-tag"])
            .expect("parse release version")
            .command
        {
            Some(Command::Release(args)) => {
                assert_eq!(args.version.as_deref(), Some("0.4.0"));
                assert!(args.no_tag);
                assert!(!args.apply);
                assert!(args.bump.is_none());
            }
            _ => panic!("expected release"),
        }
    }

    #[test]
    fn issue_commands_parse() {
        match Cli::try_parse_from([
            "tipple",
            "issue",
            "--json",
            "--provider",
            "linear",
            "list",
            "parser",
            "--state",
            "open",
        ])
        .expect("parse issue list")
        .command
        {
            Some(Command::Issue(args)) => {
                assert!(args.json);
                assert_eq!(args.provider.as_deref(), Some("linear"));
                match args.action {
                    IssueAction::List { query, state } => {
                        assert_eq!(query, vec!["parser".to_string()]);
                        assert_eq!(state.as_deref(), Some("open"));
                    }
                    _ => panic!("expected issue list"),
                }
            }
            _ => panic!("expected issue"),
        }
        match Cli::try_parse_from(["tipple", "issue", "comment", "42", "fixed", "now"])
            .expect("parse issue comment")
            .command
        {
            Some(Command::Issue(args)) => match args.action {
                IssueAction::Comment { id, text } => {
                    assert_eq!(id, "42");
                    assert_eq!(text.join(" "), "fixed now");
                }
                _ => panic!("expected issue comment"),
            },
            _ => panic!("expected issue"),
        }
    }

    #[test]
    fn preview_subcommands_parse() {
        match Cli::try_parse_from([
            "tipple",
            "preview",
            "start",
            "npm run dev",
            "--port",
            "5173",
            "--name",
            "web",
            "--timeout",
            "30",
        ])
        .expect("parse preview start")
        .command
        {
            Some(Command::Preview(args)) => match args.action {
                Some(PreviewAction::Start {
                    command,
                    port,
                    name,
                    cwd,
                    timeout,
                }) => {
                    assert_eq!(command, "npm run dev");
                    assert_eq!(port, Some(5173));
                    assert_eq!(name.as_deref(), Some("web"));
                    assert!(cwd.is_none());
                    assert_eq!(timeout, 30);
                }
                _ => panic!("expected preview start"),
            },
            _ => panic!("expected preview"),
        }
        match Cli::try_parse_from(["tipple", "preview"])
            .expect("parse preview")
            .command
        {
            Some(Command::Preview(args)) => assert!(args.action.is_none()),
            _ => panic!("expected preview"),
        }
        match Cli::try_parse_from(["tipple", "preview", "stop", "preview-1"])
            .expect("parse preview stop")
            .command
        {
            Some(Command::Preview(args)) => match args.action {
                Some(PreviewAction::Stop { id }) => assert_eq!(id, "preview-1"),
                _ => panic!("expected preview stop"),
            },
            _ => panic!("expected preview"),
        }
    }

    #[test]
    fn sessions_search_and_reindex_subcommands_parse() {
        match Cli::try_parse_from([
            "tipple", "sessions", "search", "render", "cache", "--cwd", "/tmp", "--model", "m",
            "--since", "7", "--limit", "5", "--json",
        ])
        .expect("parse search")
        .command
        {
            Some(Command::Sessions(args)) => match args.action {
                Some(SessionsAction::Search {
                    query,
                    cwd,
                    model,
                    since,
                    limit,
                    json,
                }) => {
                    assert_eq!(query, vec!["render".to_string(), "cache".to_string()]);
                    assert_eq!(cwd.as_deref(), Some("/tmp"));
                    assert_eq!(model.as_deref(), Some("m"));
                    assert_eq!(since, Some(7));
                    assert_eq!(limit, 5);
                    assert!(json);
                }
                _ => panic!("expected search"),
            },
            _ => panic!("expected sessions"),
        }
        match Cli::try_parse_from(["tipple", "sessions", "reindex"])
            .expect("parse reindex")
            .command
        {
            Some(Command::Sessions(args)) => {
                assert!(matches!(args.action, Some(SessionsAction::Reindex)))
            }
            _ => panic!("expected sessions"),
        }
    }

    #[test]
    fn sessions_subcommands_and_search_flags_parse() {
        let parse = |args: &[&str]| Cli::try_parse_from(args).expect("parse sessions");
        match parse(&[
            "tipple", "sessions", "--search", "cache", "--cwd", "/tmp", "--model", "m", "--since",
            "7",
        ])
        .command
        {
            Some(Command::Sessions(args)) => {
                assert_eq!(args.search.as_deref(), Some("cache"));
                assert_eq!(args.cwd.as_deref(), Some("/tmp"));
                assert_eq!(args.model.as_deref(), Some("m"));
                assert_eq!(args.since, Some(7));
                assert!(args.action.is_none());
            }
            _ => panic!("expected sessions args"),
        }
        match parse(&[
            "tipple", "sessions", "export", "abc", "--format", "json", "-o", "out.json",
        ])
        .command
        {
            Some(Command::Sessions(args)) => match args.action {
                Some(SessionsAction::Export { id, format, output }) => {
                    assert_eq!(id, "abc");
                    assert_eq!(format, "json");
                    assert_eq!(output.unwrap().to_string_lossy(), "out.json");
                }
                _ => panic!("expected export"),
            },
            _ => panic!("expected sessions"),
        }
        match parse(&["tipple", "sessions", "import", "dump.json"]).command {
            Some(Command::Sessions(args)) => {
                assert!(matches!(args.action, Some(SessionsAction::Import { .. })))
            }
            _ => panic!("expected sessions"),
        }
        match parse(&["tipple", "sessions", "prune", "--older-than", "30"]).command {
            Some(Command::Sessions(args)) => match args.action {
                Some(SessionsAction::Prune { older_than }) => assert_eq!(older_than, 30),
                _ => panic!("expected prune"),
            },
            _ => panic!("expected sessions"),
        }
    }

    #[test]
    #[test]
    fn sessions_fork_accepts_an_at_message_index() {
        match Cli::try_parse_from([
            "tipple",
            "sessions",
            "fork",
            "abc",
            "--at-message",
            "5",
            "--name",
            "mid",
        ])
        .expect("parse fork")
        .command
        {
            Some(Command::Sessions(args)) => match args.action {
                Some(SessionsAction::Fork {
                    id,
                    at_turn,
                    at_message,
                    name,
                }) => {
                    assert_eq!(id, "abc");
                    assert_eq!(at_turn, None);
                    assert_eq!(at_message, Some(5));
                    assert_eq!(name.as_deref(), Some("mid"));
                }
                _ => panic!("expected fork"),
            },
            _ => panic!("expected sessions"),
        }
        assert!(Cli::try_parse_from([
            "tipple",
            "sessions",
            "fork",
            "abc",
            "--at-turn",
            "1",
            "--at-message",
            "2",
        ])
        .is_err());
    }

    fn sessions_diff_subcommand_parses_and_formats() {
        match Cli::try_parse_from([
            "tipple",
            "sessions",
            "diff",
            "abc",
            "def",
            "--json",
            "--only-changes",
            "--include-thinking",
            "--ignore-whitespace",
            "--max-chars",
            "80",
            "-o",
            "diff.json",
        ])
        .expect("parse diff")
        .command
        {
            Some(Command::Sessions(args)) => match args.action {
                Some(SessionsAction::Diff {
                    left,
                    right,
                    json,
                    only_changes,
                    include_thinking,
                    ignore_whitespace,
                    max_chars,
                    output,
                }) => {
                    assert_eq!(left, "abc");
                    assert_eq!(right, "def");
                    assert!(json);
                    assert!(only_changes);
                    assert!(include_thinking);
                    assert!(ignore_whitespace);
                    assert_eq!(max_chars, 80);
                    assert_eq!(output.unwrap().to_string_lossy(), "diff.json");
                }
                _ => panic!("expected diff"),
            },
            _ => panic!("expected sessions"),
        }
        let side = tipple_session::TranscriptSide {
            id: "abc".to_string(),
            title: Some("fix tests".to_string()),
            model: "mock-model".to_string(),
            cwd: "/work".to_string(),
            messages: 2,
            steps: 3,
            turns: 1,
            usage: Default::default(),
            cost_usd: Some(0.001),
        };
        let diff = tipple_session::TranscriptDiff {
            left: side.clone(),
            right: tipple_session::TranscriptSide {
                id: "def".to_string(),
                ..side
            },
            entries: vec![
                tipple_session::DiffEntry {
                    op: tipple_session::DiffOp::Same,
                    left_index: Some(0),
                    right_index: Some(0),
                    role: "user".to_string(),
                    kind: "text".to_string(),
                    left: Some("fix the tests".to_string()),
                    right: Some("fix the tests".to_string()),
                },
                tipple_session::DiffEntry {
                    op: tipple_session::DiffOp::Changed,
                    left_index: Some(1),
                    right_index: Some(1),
                    role: "assistant".to_string(),
                    kind: "text".to_string(),
                    left: Some("left answer".to_string()),
                    right: Some("right answer".to_string()),
                },
            ],
            same: 1,
            changed: 1,
            removed: 0,
            added: 0,
        };
        let rendered = format_transcript_diff(&diff, false, 0);
        assert!(rendered.contains("  user text: fix the tests"));
        assert!(rendered.contains("- assistant text: left answer"));
        assert!(rendered.contains("+ assistant text: right answer"));
        assert!(rendered.contains("1 identical, 1 changed, 0 removed, 0 added"));
        let changes_only = format_transcript_diff(&diff, true, 0);
        assert!(!changes_only.contains("fix the tests"));
    }

    #[test]
    fn session_search_results_format_with_snippets() {
        let results = vec![tipple_session::SessionSearchResult {
            session_id: "abc123".to_string(),
            title: Some("Cache pass".to_string()),
            last_used: 1_700_000_000_000,
            snippet: "...the render cache is warm...".to_string(),
            message_index: 2,
            score: 1.5,
        }];
        let text = format_session_search(&results);
        assert!(text.contains("1. Cache pass  abc123"));
        assert!(text.contains("score 1.50"));
        assert!(text.contains("turn #3"));
        assert!(text.contains("render cache is warm"));
        assert!(format_session_search(&[]).contains("no matching sessions"));
        let json = format_session_search_json(&results);
        assert!(json.contains("\"rank\": 1"));
        assert!(json.contains("\"session_id\": \"abc123\""));
        assert!(json.contains("\"score\": 1.5"));
    }
    #[test]
    fn stats_args_parse_days_and_json_flag() {
        let parsed =
            Cli::try_parse_from(["tipple", "stats", "--days", "14", "--json"]).expect("stats");
        match parsed.command {
            Some(Command::Stats(args)) => {
                assert_eq!(args.days, 14);
                assert!(args.json);
            }
            _ => panic!("expected stats args"),
        }
        let defaults = Cli::try_parse_from(["tipple", "stats"]).expect("stats default");
        match defaults.command {
            Some(Command::Stats(args)) => {
                assert_eq!(args.days, 30);
                assert!(!args.json);
            }
            _ => panic!("expected stats args"),
        }
    }

    #[test]
    fn usage_args_parse_days_and_json_flag() {
        let parsed =
            Cli::try_parse_from(["tipple", "usage", "--days", "3", "--json"]).expect("usage");
        match parsed.command {
            Some(Command::Usage(args)) => {
                assert_eq!(args.days, 3);
                assert!(args.json);
            }
            _ => panic!("expected usage args"),
        }
        let defaults = Cli::try_parse_from(["tipple", "usage"]).expect("usage default");
        match defaults.command {
            Some(Command::Usage(args)) => {
                assert_eq!(args.days, 7);
                assert!(!args.json);
            }
            _ => panic!("expected usage args"),
        }
    }

    #[test]
    fn upgrades_args_parse_apply_and_package_flags() {
        let parsed = Cli::try_parse_from([
            "tipple",
            "upgrades",
            "--apply",
            "--all",
            "--package",
            "serde",
            "--package",
            "tokio",
            "--timeout",
            "60000",
            "--json",
        ])
        .expect("upgrades");
        match parsed.command {
            Some(Command::Upgrades(args)) => {
                assert!(args.apply);
                assert!(args.all);
                assert_eq!(args.packages, vec!["serde", "tokio"]);
                assert_eq!(args.timeout, Some(60000));
                assert!(args.json);
            }
            _ => panic!("expected upgrades args"),
        }
        let defaults = Cli::try_parse_from(["tipple", "upgrades"]).expect("upgrades default");
        match defaults.command {
            Some(Command::Upgrades(args)) => {
                assert!(!args.apply);
                assert!(!args.all);
                assert!(args.packages.is_empty());
                assert!(args.timeout.is_none());
            }
            _ => panic!("expected upgrades args"),
        }
    }

    #[test]
    fn dashboard_serve_args_parse_flags() {
        let parsed = Cli::try_parse_from([
            "tipple",
            "dashboard",
            "serve",
            "--port",
            "9001",
            "--token",
            "abc123",
            "--days",
            "7",
            "--session-limit",
            "4",
            "--no-issues",
            "--print-url",
        ])
        .expect("dashboard serve");
        match parsed.command {
            Some(Command::Dashboard(args)) => match args.action {
                Some(DashboardAction::Serve(serve)) => {
                    assert_eq!(serve.port, 9001);
                    assert_eq!(serve.token.as_deref(), Some("abc123"));
                    assert_eq!(serve.days, 7);
                    assert_eq!(serve.session_limit, 4);
                    assert!(serve.no_issues);
                    assert!(serve.print_url);
                }
                _ => panic!("expected dashboard serve action"),
            },
            _ => panic!("expected dashboard command"),
        }
        let defaults = Cli::try_parse_from(["tipple", "dashboard", "serve", "--print-url"])
            .expect("dashboard serve defaults");
        match defaults.command {
            Some(Command::Dashboard(args)) => match args.action {
                Some(DashboardAction::Serve(serve)) => {
                    assert_eq!(serve.port, 8788);
                    assert_eq!(serve.days, 30);
                    assert_eq!(serve.session_limit, 10);
                    assert!(serve.token.is_none());
                    assert!(!serve.no_issues);
                }
                _ => panic!("expected dashboard serve action"),
            },
            _ => panic!("expected dashboard command"),
        }
    }

    #[test]
    fn dashboard_args_parse_paths_and_flags() {
        let parsed = Cli::try_parse_from([
            "tipple",
            "dashboard",
            "repo-a",
            "repo-b",
            "--days",
            "30",
            "--session-limit",
            "4",
            "--html",
        ])
        .expect("dashboard");
        match parsed.command {
            Some(Command::Dashboard(args)) => {
                assert_eq!(args.paths.len(), 2);
                assert_eq!(args.days, 30);
                assert_eq!(args.session_limit, 4);
                assert!(args.html);
                assert!(!args.json);
                assert!(!args.no_issues);
            }
            _ => panic!("expected dashboard args"),
        }
        let defaults = Cli::try_parse_from(["tipple", "dashboard"]).expect("dashboard default");
        match defaults.command {
            Some(Command::Dashboard(args)) => {
                assert!(args.paths.is_empty());
                assert_eq!(args.days, 90);
                assert_eq!(args.limit, 5);
                assert_eq!(args.session_limit, 10);
            }
            _ => panic!("expected dashboard args"),
        }
    }

    #[test]
    fn health_args_parse_paths_and_flags() {
        let parsed = Cli::try_parse_from([
            "tipple", "health", "repo-a", "repo-b", "--days", "30", "--limit", "5", "--html",
        ])
        .expect("health");
        match parsed.command {
            Some(Command::Health(args)) => {
                assert_eq!(args.paths.len(), 2);
                assert_eq!(args.days, 30);
                assert_eq!(args.limit, 5);
                assert!(args.html);
                assert!(!args.json);
                assert!(!args.no_issues);
            }
            _ => panic!("expected health args"),
        }
        let defaults = Cli::try_parse_from(["tipple", "health"]).expect("health default");
        match defaults.command {
            Some(Command::Health(args)) => {
                assert!(args.paths.is_empty());
                assert_eq!(args.days, 90);
                assert_eq!(args.limit, 10);
            }
            _ => panic!("expected health args"),
        }
    }

    #[test]
    fn audit_args_parse_fix_json_and_command_flag() {
        let parsed = Cli::try_parse_from([
            "tipple",
            "audit",
            "--fix",
            "--json",
            "--command",
            "my-audit --json",
        ])
        .expect("audit");
        match parsed.command {
            Some(Command::Audit(args)) => {
                assert!(args.fix);
                assert!(args.json);
                assert_eq!(args.command.as_deref(), Some("my-audit --json"));
            }
            _ => panic!("expected audit args"),
        }
        let defaults = Cli::try_parse_from(["tipple", "audit"]).expect("audit default");
        match defaults.command {
            Some(Command::Audit(args)) => {
                assert!(!args.fix);
                assert!(!args.json);
                assert!(args.command.is_none());
            }
            _ => panic!("expected audit args"),
        }
    }

    #[test]
    fn usage_report_and_json_cover_totals_groups_and_days() {
        use tipple_tui::usage::{UsageDayView, UsageTotalsView, UsageView};
        let totals = UsageTotalsView {
            cost_micros: 1_250_000,
            input_tokens: 100,
            output_tokens: 50,
            cache_creation_input_tokens: 30,
            cache_read_input_tokens: 60,
            requests: 3,
        };
        let view = UsageView {
            total: totals.clone(),
            today: UsageTotalsView {
                cost_micros: 1_000_000,
                input_tokens: 80,
                output_tokens: 40,
                cache_creation_input_tokens: 20,
                cache_read_input_tokens: 40,
                requests: 2,
            },
            last_days: vec![UsageDayView {
                day: "2027-01-01".to_string(),
                totals: UsageTotalsView {
                    cost_micros: 1_000_000,
                    input_tokens: 80,
                    output_tokens: 40,
                    cache_creation_input_tokens: 20,
                    cache_read_input_tokens: 40,
                    requests: 2,
                },
            }],
            by_model: vec![("demo-model".to_string(), totals.clone())],
            by_provider: vec![("demo".to_string(), totals)],
            session: Some(tipple_tui::usage::UsageSessionView {
                session: "s-1".to_string(),
                totals: UsageTotalsView {
                    cost_micros: 1_000_000,
                    input_tokens: 80,
                    output_tokens: 40,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    requests: 2,
                },
                turns: vec![tipple_tui::usage::UsageTurnView {
                    turn: 1,
                    requests: 2,
                    tokens: 120,
                    cost_micros: 1_000_000,
                }],
            }),
        };
        let report = format_usage_report(&view, 7);
        assert!(report.contains("Usage (last 7 days)"));
        assert!(report.contains("Today"));
        assert!(report.contains("2027-01-01"));
        assert!(report.contains("demo-model"));
        assert!(report.contains("$1.2500"));
        assert!(report.contains("Session    $1.0000  2 requests  1 turns"));
        assert!(report.contains("turn 1   $1.0000  2 req  120 tokens"));
        let json: serde_json::Value =
            serde_json::from_str(&format_usage_json(&view, 7)).expect("usage json");
        assert_eq!(json["days"], 7);
        assert_eq!(json["total"]["requests"], 3);
        assert_eq!(json["total"]["cost_usd"], 1.25);
        assert_eq!(json["today"]["requests"], 2);
        assert_eq!(json["last_days"][0]["day"], "2027-01-01");
        assert_eq!(json["by_model"]["demo-model"]["input_tokens"], 100);
        assert_eq!(json["total"]["cache_creation_input_tokens"], 30);
        assert_eq!(json["total"]["cache_read_input_tokens"], 60);
        assert_eq!(json["today"]["cache_creation_input_tokens"], 20);
        assert_eq!(json["last_days"][0]["cache_read_input_tokens"], 40);
        assert_eq!(
            json["by_model"]["demo-model"]["cache_read_input_tokens"],
            60
        );
        assert_eq!(json["by_provider"]["demo"]["requests"], 3);
        assert_eq!(json["session"]["session"], "s-1");
        assert_eq!(json["session"]["cost_usd"], 1.0);
        assert_eq!(json["session"]["turns"][0]["turn"], 1);
        assert_eq!(json["session"]["turns"][0]["tokens"], 120);
    }

    #[test]
    fn worklog_output_warns_about_skipped_lines() {
        let clean = worklog_output("ok\n".to_string(), 0);
        assert_eq!(clean.code, 0);
        assert!(clean.stderr.is_empty());
        let warned = worklog_output("ok\n".to_string(), 1);
        assert_eq!(warned.code, 0);
        assert_eq!(warned.stdout, "ok\n");
        assert!(
            warned
                .stderr
                .contains("warning: skipped 1 unreadable worklog line in entries.jsonl"),
            "{}",
            warned.stderr
        );
        let plural = worklog_output(String::new(), 3);
        assert!(plural.stderr.contains("skipped 3 unreadable worklog lines"));
    }

    #[test]
    fn top_level_cwd_flag_parses_for_the_tui_and_run_keeps_its_own() {
        let tui = Cli::try_parse_from(["tipple", "--cwd", "/tmp"]).expect("parse tui cwd");
        assert_eq!(tui.cwd.as_deref(), Some(std::path::Path::new("/tmp")));
        assert!(tui.command.is_none());
        let run = Cli::try_parse_from(["tipple", "run", "--cwd", "/tmp", "hello"])
            .expect("parse run cwd");
        match run.command {
            Some(Command::Run(args)) => {
                assert_eq!(args.cwd.as_deref(), Some(std::path::Path::new("/tmp")));
            }
            _ => panic!("expected run args"),
        }
    }

    #[test]
    fn memory_subcommands_parse_arguments() {
        let list = Cli::try_parse_from(["tipple", "memory"]).expect("memory");
        match list.command {
            Some(Command::Memory(args)) => assert!(args.action.is_none()),
            _ => panic!("expected memory"),
        }
        let add = Cli::try_parse_from(["tipple", "memory", "add", "prefer", "small", "diffs"])
            .expect("memory add");
        match add.command {
            Some(Command::Memory(args)) => match args.action {
                Some(MemoryAction::Add { text, project }) => {
                    assert_eq!(text.join(" "), "prefer small diffs");
                    assert!(!project);
                }
                _ => panic!("expected memory add"),
            },
            _ => panic!("expected memory"),
        }
        let project = Cli::try_parse_from(["tipple", "memory", "add", "--project", "use tabs"])
            .expect("memory add project");
        match project.command {
            Some(Command::Memory(args)) => match args.action {
                Some(MemoryAction::Add { text, project }) => {
                    assert_eq!(text.join(" "), "use tabs");
                    assert!(project);
                }
                _ => panic!("expected memory add"),
            },
            _ => panic!("expected memory"),
        }
        let remove = Cli::try_parse_from(["tipple", "memory", "remove", "2"]).expect("remove");
        match remove.command {
            Some(Command::Memory(args)) => match args.action {
                Some(MemoryAction::Remove { target }) => assert_eq!(target.join(" "), "2"),
                _ => panic!("expected memory remove"),
            },
            _ => panic!("expected memory"),
        }
    }

    #[test]
    fn memory_list_formats_scopes_paths_and_numbered_entries() {
        use tipple_config::{MemoryEntry, MemoryPaths, MemoryScope};
        let paths = MemoryPaths {
            global: PathBuf::from("/home/u/.config/tippletree/memory.md"),
            project: PathBuf::from("/repo/.tippletree/memory.md"),
        };
        let entries = vec![
            MemoryEntry {
                scope: MemoryScope::Global,
                text: "Answer in plain prose".to_string(),
            },
            MemoryEntry {
                scope: MemoryScope::Project,
                text: "Prefer small diffs".to_string(),
            },
            MemoryEntry {
                scope: MemoryScope::Project,
                text: "Run cargo test before pushing".to_string(),
            },
        ];
        let text = format_memory_list(&entries, &paths);
        assert!(text.contains("global  /home/u/.config/tippletree/memory.md"));
        assert!(text.contains("project /repo/.tippletree/memory.md"));
        assert!(text.contains("  1. Answer in plain prose"));
        assert!(text.contains("  2. Prefer small diffs"));
        assert!(text.contains("  3. Run cargo test before pushing"));
        assert!(text.contains("tipple memory add"));
        let empty = format_memory_list(&[], &paths);
        assert!(empty.contains("global"));
        assert!(empty.contains("(none)"));
    }

    #[test]
    fn update_404_maps_to_a_friendly_notice() {
        let missing = tipple_updater::UpdateError::Http {
            status: 404,
            message: "{}".to_string(),
        };
        assert!(update_error_notice(&missing)
            .unwrap_or_default()
            .contains("no published releases"));
        let server = tipple_updater::UpdateError::Http {
            status: 500,
            message: "oops".to_string(),
        };
        assert!(update_error_notice(&server).is_none());
        let network = tipple_updater::UpdateError::Network("offline".to_string());
        assert!(update_error_notice(&network).is_none());
    }

    #[test]
    fn memory_remove_errors_drop_the_invalid_entry_prefix() {
        let missing =
            tipple_config::MemoryError::Invalid("no memory entry matches: nope".to_string());
        assert_eq!(memory_error_text(&missing), "no memory entry matches: nope");
        let ambiguous =
            tipple_config::MemoryError::Invalid("multiple entries match: small".to_string());
        assert_eq!(
            memory_error_text(&ambiguous),
            "multiple entries match: small"
        );
        let empty = tipple_config::MemoryError::Invalid("entry is empty".to_string());
        assert_eq!(
            memory_error_text(&empty),
            "invalid memory entry: entry is empty"
        );
    }

    #[test]
    fn themes_listing_shows_sources_and_precedence() {
        let root = std::env::temp_dir().join(format!("tipple-cli-themes-{}", std::process::id()));
        let user = root.join("user");
        let project = root.join("project");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(user.join("aurora.toml"), "accent = \"#111111\"\n").unwrap();
        std::fs::write(project.join("aurora.toml"), "accent = \"#222222\"\n").unwrap();
        std::fs::write(user.join("broken.toml"), "accent = \"oops\"\n").unwrap();
        let catalog = tipple_tui::theme::ThemeCatalog::load_with_dirs(&user, &project);
        let text = format_themes(&catalog, "tippletree");
        assert!(text.contains("dark"));
        assert!(text.contains("built-in"));
        assert!(text.contains("aurora"));
        assert!(text.contains("project"));
        assert!(text.contains("aurora.toml"));
        assert_eq!(catalog.warnings().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn themes_command_lists_builtins() {
        let output = run(["tipple", "themes", "list"]);
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("dark"));
        assert!(output.stdout.contains("high-contrast"));
        assert_eq!(
            output
                .stdout
                .lines()
                .filter(|line| line.starts_with("* "))
                .count(),
            1
        );
        let json = run(["tipple", "themes", "list", "--json"]);
        assert_eq!(json.code, 0);
        let parsed: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
        let themes = parsed["themes"].as_array().unwrap();
        assert!(themes.len() >= 6);
        let active: Vec<_> = themes
            .iter()
            .filter(|theme| theme["active"] == true)
            .map(|theme| theme["name"].as_str().unwrap())
            .collect();
        assert_eq!(active.len(), 1);
        assert_eq!(parsed["active"], active[0]);
    }

    #[test]
    fn theme_listing_marks_the_active_theme_and_reports_json() {
        let catalog = tipple_tui::theme::ThemeCatalog::builtin();
        let text = format_themes(&catalog, "light");
        let active_lines: Vec<_> = text.lines().filter(|line| line.starts_with("* ")).collect();
        assert_eq!(active_lines.len(), 1);
        assert!(active_lines[0].starts_with("* light"));
        assert!(text.contains("  dark"));
        let raw = format_themes_json(&catalog, "light");
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["active"], "light");
        let light = parsed["themes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|theme| theme["name"] == "light")
            .unwrap();
        assert_eq!(light["active"], true);
        assert_eq!(light["source"], "built-in");
        assert!(light["path"].is_null());
    }

    #[test]
    fn git_passthrough_collects_trailing_arguments() {
        let cli = Cli::try_parse_from(["tipple", "git", "status", "--short"]).unwrap();
        match cli.command {
            Some(Command::Git(args)) => {
                assert_eq!(args.args, vec!["status".to_string(), "--short".to_string()])
            }
            _ => panic!("expected git command"),
        }
    }

    #[test]
    fn telemetry_and_bug_commands_parse() {
        let cli = Cli::try_parse_from(["tipple", "telemetry", "summary", "--json"]).unwrap();
        match cli.command {
            Some(Command::Telemetry(args)) => match args.action {
                Some(TelemetryAction::Summary { json }) => assert!(json),
                _ => panic!("expected telemetry summary"),
            },
            _ => panic!("expected telemetry command"),
        }
        let cli = Cli::try_parse_from(["tipple", "telemetry", "clear"]).unwrap();
        match cli.command {
            Some(Command::Telemetry(args)) => {
                assert!(matches!(args.action, Some(TelemetryAction::Clear)))
            }
            _ => panic!("expected telemetry command"),
        }
        let cli =
            Cli::try_parse_from(["tipple", "bug", "bundle", "--out", "/tmp/b.tar.gz"]).unwrap();
        match cli.command {
            Some(Command::Bug(args)) => match args.action {
                Some(BugAction::Bundle { out }) => {
                    assert_eq!(out.as_deref(), Some(std::path::Path::new("/tmp/b.tar.gz")))
                }
                _ => panic!("expected bug bundle"),
            },
            _ => panic!("expected bug command"),
        }
    }

    #[test]
    fn safe_flag_parses_globally() {
        let cli = Cli::try_parse_from(["tipple", "--safe", "run", "hello"]).unwrap();
        assert!(cli.safe);
        let cli = Cli::try_parse_from(["tipple", "run", "--safe", "hello"]).unwrap();
        assert!(cli.safe);
        let cli = Cli::try_parse_from(["tipple", "run", "hello"]).unwrap();
        assert!(!cli.safe);
    }

    #[test]
    fn env_command_parses_list_show_and_run() {
        let cli = Cli::try_parse_from(["tipple", "env"]).unwrap();
        match cli.command {
            Some(Command::Env(args)) => assert!(args.action.is_none()),
            _ => panic!("expected env command"),
        }
        let cli = Cli::try_parse_from(["tipple", "env", "list"]).unwrap();
        match cli.command {
            Some(Command::Env(args)) => assert!(matches!(args.action, Some(EnvAction::List))),
            _ => panic!("expected env command"),
        }
        let cli = Cli::try_parse_from(["tipple", "env", "show", "test"]).unwrap();
        match cli.command {
            Some(Command::Env(args)) => match args.action {
                Some(EnvAction::Show { name }) => assert_eq!(name, "test"),
                _ => panic!("expected env show"),
            },
            _ => panic!("expected env command"),
        }
        let cli = Cli::try_parse_from(["tipple", "env", "run", "test", "--dry-run"]).unwrap();
        match cli.command {
            Some(Command::Env(args)) => match args.action {
                Some(EnvAction::Run { name, dry_run }) => {
                    assert_eq!(name, "test");
                    assert!(dry_run);
                }
                _ => panic!("expected env run"),
            },
            _ => panic!("expected env command"),
        }
    }

    #[test]
    fn fork_compare_formats_answers_and_files_side_by_side() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-fork-compare-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = tipple_session::SessionStore::new(&dir);
        let parent = store.create("/tmp/project", "model-x").unwrap();
        parent
            .append_message(&tipple_provider::Message::user("question"))
            .unwrap();
        parent
            .append_message(&tipple_provider::Message::assistant("parent answer"))
            .unwrap();
        let fork_a = store.fork_session(parent.id(), None, Some("a")).unwrap();
        fork_a
            .session
            .append_message(&tipple_provider::Message::user("go left"))
            .unwrap();
        fork_a
            .session
            .append_message(&tipple_provider::Message::assistant("left answer"))
            .unwrap();
        let fork_b = store.fork_session(parent.id(), None, Some("b")).unwrap();
        fork_b
            .session
            .append_message(&tipple_provider::Message::assistant("right answer"))
            .unwrap();
        let text = format_compare(&store, fork_a.session.id(), fork_b.session.id()).unwrap();
        assert!(text.contains("left answer"));
        assert!(text.contains("right answer"));
        assert!(text.contains("files changed:"));
        let forks = store.forks_of(parent.id()).unwrap();
        let listed = format_forks(&store, parent.id(), &forks);
        assert!(listed.contains("[a]"));
        assert!(listed.contains("left answer"));
        assert!(listed.contains("in / 0 out tokens"));
        assert!(format_forks(&store, "other", &[]).contains("no forks"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_compare_reports_turn_diffs_and_file_sets() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-session-compare-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = tipple_session::SessionStore::new(&dir);
        let left = store.create("/tmp/project", "model-x").unwrap();
        left.append_message(&tipple_provider::Message::user("first prompt"))
            .unwrap();
        left.append_message(&tipple_provider::Message::new(
            tipple_provider::Role::Assistant,
            vec![tipple_provider::Content::text("left answer")],
        ))
        .unwrap();
        left.append_message(&tipple_provider::Message::new(
            tipple_provider::Role::Assistant,
            vec![tipple_provider::Content::tool_use(
                "call_1",
                "write",
                serde_json::json!({"path": "src/only-a.rs", "content": "x"}),
            )],
        ))
        .unwrap();
        let right = store.create("/tmp/project", "model-x").unwrap();
        right
            .append_message(&tipple_provider::Message::user("second prompt"))
            .unwrap();
        right
            .append_message(&tipple_provider::Message::assistant("right answer"))
            .unwrap();
        let text = format_compare(&store, left.id(), right.id()).unwrap();
        assert!(text.contains("turns: 0 same, 1 changed"), "{text}");
        assert!(text.contains("~ turn 1"), "{text}");
        assert!(text.contains("first prompt"), "{text}");
        assert!(text.contains("second prompt"), "{text}");
        assert!(text.contains("src/only-a.rs"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sessions_not_found_error_points_at_sessions_list() {
        let missing = sessions_error(tipple_session::SessionError::NotFound("nope".to_string()));
        assert_eq!(missing.code, 1);
        assert!(missing
            .stderr
            .contains("tipple sessions: session not found: nope"));
        assert!(missing.stderr.contains("`tipple sessions list`"));
        let other = sessions_error("boom");
        assert_eq!(other.stderr, "tipple sessions: boom\n");
        assert!(!other.stderr.contains("tipple sessions list"));
    }
}
