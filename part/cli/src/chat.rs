use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use tipple_tools::{ChangeReviewer, HunkChoice, PendingChange, ReviewResponse};

use tipple_config::{CommandInvocation, CommandResolver, Config};
use tipple_loop::{AgentLoop, Cancellation, DEFAULT_MAX_TURNS};
use tipple_provider::{Message, Provider};
use tipple_session::{Session, SessionStore};

use crate::run::{
    apply_agent_instructions, apply_agent_tools, loop_config, resolve_agent,
    stream_agent_with_history_cancel, tool_registry_in, AgentSelection,
};

pub const PROMPT: &str = "› ";
pub const CONTINUATION_PROMPT: &str = "… ";

pub const CHAT_HELP: &str = "\
Commands:
  /model <name>   switch model
  /agent <name>   switch agent (general, plan, explore, testgen, or custom)
  /compact [preview] compact conversation history, or preview the summary without applying it
  /git <cmd>      git status/stage/unstage/discard/commit/branch/stash/fetch/pull/push/pr/log/blame/conflicts/resolve
  /pr [title]     commit, push, and open a pull request for workspace changes
  /pr narrative [--issue ref] [--base ref] generate a PR narrative from the diff
  /pr review <n> [--apply] [--dry-run] [--max-comments N] read review comments, apply suggested fixes, reply, and re-request review
  /ci watch <n> [--once] [--no-fix] watch CI checks for a pull request and attempt fixes
  /issue <n> | /issue list [query] | /issue create <title> load, list, or create tracker issues
  /commit [message] [--all] [--allow-secrets] scan staged changes for secrets, then commit
  /commit-style [write] learn the repo's commit message style and suggest a subject, or write the convention when given `write`
  /signing [status|setup ssh [key]|setup gpg <key>] commit signing configuration
  /protect [branch]  check GitHub branch protection for a branch
  /audit [--fix] [command] audit dependencies for known vulnerabilities (cargo audit, npm audit, pip-audit)
  /snippet [name] expand a saved prompt snippet; with no name, list snippets
  /snippets       list prompt snippets
  /sessions       list saved sessions
  /subagents      list child sessions spawned from this session
  /resume <id>    continue a saved session
  /new            start a new session
  /fork [label]   fork this session and switch to the fork
  /forks          list forks of this session
  /compare <a> <b> compare two forks side by side
  /help           show this help
  /quit           exit chat

Attach images by including an image path like @shot.png in your message
(max 5 MiB; png, jpeg, gif, webp).

Type a message to send it. End a line with \\ to continue on the next line,
or leave a code fence open. Ctrl+C cancels the current turn; Ctrl+D exits.
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatCommand {
    Empty,
    Prompt(String),
    Model(Option<String>),
    Agent(Option<String>),
    Compact,
    CompactPreview,
    CompactWithSummary(String),
    Git(Option<String>),
    Pr(Option<String>),
    Ci(Option<String>),
    Issue(Option<String>),
    Commit(Option<String>),
    CommitStyle(Option<String>),
    Signing(Option<String>),
    Protect(Option<String>),
    Audit(Option<String>),
    Sessions,
    Subagents,
    Snippet(Option<String>),
    Resume(Option<String>),
    New,
    Fork(Option<String>),
    Forks,
    Compare(String, String),
    Help,
    Quit,
    Unknown(String),
}

pub fn parse_chat_input(input: &str) -> ChatCommand {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return ChatCommand::Empty;
    }
    let Some(rest) = trimmed.strip_prefix('/') else {
        return ChatCommand::Prompt(trimmed.to_string());
    };
    let mut parts = rest.splitn(2, char::is_whitespace);
    let name = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let arg = parts.next().unwrap_or("").trim();
    let arg = if arg.is_empty() {
        None
    } else {
        Some(arg.to_string())
    };
    match name.as_str() {
        "model" => ChatCommand::Model(arg),
        "agent" => ChatCommand::Agent(arg),
        "compact" => match arg.as_deref() {
            Some("preview") => ChatCommand::CompactPreview,
            Some(text) => ChatCommand::CompactWithSummary(text.to_string()),
            None => ChatCommand::Compact,
        },
        "git" => ChatCommand::Git(arg),
        "pr" => ChatCommand::Pr(arg),
        "ci" => ChatCommand::Ci(arg),
        "issue" | "issues" => ChatCommand::Issue(arg),
        "commit" => ChatCommand::Commit(arg),
        "commit-style" | "style" => ChatCommand::CommitStyle(arg),
        "signing" => ChatCommand::Signing(arg),
        "protect" | "protection" => ChatCommand::Protect(arg),
        "audit" => ChatCommand::Audit(arg),
        "sessions" => ChatCommand::Sessions,
        "subagent" | "subagents" => ChatCommand::Subagents,
        "snippet" | "snippets" => ChatCommand::Snippet(arg),
        "resume" => ChatCommand::Resume(arg),
        "new" => ChatCommand::New,
        "fork" => ChatCommand::Fork(arg),
        "forks" => ChatCommand::Forks,
        "compare" => {
            let tokens: Vec<String> = arg
                .as_deref()
                .unwrap_or("")
                .split_whitespace()
                .map(str::to_string)
                .collect();
            match (tokens.first(), tokens.get(1)) {
                (Some(a), Some(b)) => ChatCommand::Compare(a.clone(), b.clone()),
                _ => ChatCommand::Compare(String::new(), String::new()),
            }
        }
        "help" => ChatCommand::Help,
        "quit" | "exit" => ChatCommand::Quit,
        other => ChatCommand::Unknown(other.to_string()),
    }
}

pub fn has_open_code_fence(input: &str) -> bool {
    let mut open = false;
    for line in input.lines() {
        if line.matches("```").count() % 2 == 1 {
            open = !open;
        }
    }
    open
}

pub fn needs_continuation(input: &str) -> bool {
    input.trim_end().ends_with('\\') || has_open_code_fence(input)
}

pub fn read_prompt<R: BufRead, W: Write>(
    input: &mut R,
    out: &mut W,
) -> std::io::Result<Option<String>> {
    let mut accumulated = String::new();
    let mut first = true;
    loop {
        if first {
            write!(out, "{PROMPT}")?;
        } else {
            write!(out, "{CONTINUATION_PROMPT}")?;
        }
        out.flush()?;
        first = false;
        let mut line = String::new();
        let read = input.read_line(&mut line)?;
        if read == 0 {
            if accumulated.trim().is_empty() {
                return Ok(None);
            }
            return Ok(Some(accumulated));
        }
        let line = line.trim_end_matches(['\n', '\r']);
        let always_trailing = line.trim_end().ends_with('\\');
        let segment = if always_trailing {
            let trimmed = line.trim_end();
            &trimmed[..trimmed.len() - 1]
        } else {
            line
        };
        if !accumulated.is_empty() {
            accumulated.push('\n');
        }
        accumulated.push_str(segment);
        if always_trailing {
            continue;
        }
        if has_open_code_fence(&accumulated) {
            continue;
        }
        return Ok(Some(accumulated));
    }
}

struct ChatReviewer;

#[async_trait::async_trait]
impl ChangeReviewer for ChatReviewer {
    async fn review(&self, change: &PendingChange) -> ReviewResponse {
        let hunks = change.hunks.len();
        let change = change.clone();
        tokio::task::spawn_blocking(move || {
            let stdin = std::io::stdin();
            let mut input = stdin.lock();
            let mut out = std::io::stdout();
            review_change_blocking(&change, &mut input, &mut out)
        })
        .await
        .unwrap_or_else(|_| ReviewResponse::reject_all(hunks))
    }
}

pub fn review_change_blocking<R: BufRead, W: Write>(
    change: &PendingChange,
    input: &mut R,
    out: &mut W,
) -> ReviewResponse {
    let _ = writeln!(out, "review: {}", change.summary());
    let _ = out.flush();
    let mut choices = Vec::with_capacity(change.hunks.len());
    for (index, hunk) in change.hunks.iter().enumerate() {
        let _ = writeln!(
            out,
            "  hunk {}/{} {}",
            index + 1,
            change.hunks.len(),
            hunk.header()
        );
        for line in &hunk.old_lines {
            let _ = writeln!(out, "  -{line}");
        }
        for line in &hunk.new_lines {
            let _ = writeln!(out, "  +{line}");
        }
        let choice = loop {
            let _ = write!(out, "  [a]pprove [r]eject [e]dit: ");
            let _ = out.flush();
            let mut line = String::new();
            if input.read_line(&mut line).unwrap_or(0) == 0 {
                break HunkChoice::Reject;
            }
            match line.trim().to_ascii_lowercase().as_str() {
                "a" | "approve" | "y" => break HunkChoice::Approve,
                "r" | "reject" | "n" => break HunkChoice::Reject,
                "e" | "edit" => {
                    let _ = writeln!(out, "  replacement lines (end with a single .):");
                    let mut replacement = String::new();
                    loop {
                        let mut edit_line = String::new();
                        if input.read_line(&mut edit_line).unwrap_or(0) == 0 {
                            break;
                        }
                        let trimmed = edit_line.trim_end_matches(['\n', '\r']);
                        if trimmed == "." {
                            break;
                        }
                        if !replacement.is_empty() {
                            replacement.push('\n');
                        }
                        replacement.push_str(trimmed);
                    }
                    break HunkChoice::Edit(replacement);
                }
                _ => continue,
            }
        };
        choices.push(choice);
    }
    let accepted = choices
        .iter()
        .any(|choice| !matches!(choice, HunkChoice::Reject));
    ReviewResponse { accepted, choices }
}

pub struct ChatRuntime {
    pub config: Config,
    pub cwd: PathBuf,
    pub provider_name: String,
    pub provider: Arc<dyn Provider>,
    pub model: String,
    pub max_turns: usize,
    pub read_only: bool,
    pub agent: AgentSelection,
    pub commands: CommandResolver,
    pub store: SessionStore,
    pub session: Option<Arc<Session>>,
    pub history: Vec<Message>,
}

impl ChatRuntime {
    pub fn apply_config(&mut self, config: Config) {
        let registry = tipple_provider::ProviderRegistry::from_config(&config);
        if let Ok(provider) = registry.resolve(&self.provider_name) {
            self.provider = provider;
        }
        self.config = config;
    }

    fn build_loop(&self) -> (tipple_loop::LoopConfig, Arc<tipple_tools::ToolRegistry>) {
        let agent = crate::run::with_read_only(self.agent.clone(), self.read_only);
        let tools = apply_agent_tools(tool_registry_in(&self.config, &self.cwd), &agent);
        if self.config.review.enabled && !self.config.review.auto_approve {
            tools.wrap_review_tools(Arc::new(ChatReviewer));
        }
        let config = apply_agent_instructions(
            loop_config(&self.provider_name, &self.model, self.max_turns)
                .with_model_roles(&self.config.roles)
                .with_second_opinion_config(&self.config.second_opinion)
                .with_audit(&self.config.audit)
                .with_teams(&self.config.teams)
                .with_fallback_models(self.config.general.fallback_models.clone()),
            &tools,
            &self.agent,
        );
        (config, tools)
    }

    async fn run_turn<W: Write, E: Write>(
        &mut self,
        mut prompt: String,
        out: &mut W,
        err: &mut E,
        watch_signals: bool,
    ) {
        let image_paths = tipple_tui::mentions::image_attachment_paths(&prompt, &self.cwd);
        let mut images = Vec::new();
        for path in &image_paths {
            match tipple_provider::ImageContent::from_path(path, tipple_provider::MAX_IMAGE_BYTES) {
                Ok(image) => images.push(image),
                Err(error) => {
                    let _ = writeln!(err, "warning: image {} skipped: {error}", path.display());
                }
            }
        }
        if !images.is_empty() && !tipple_provider::supports_images(&self.provider_name, &self.model)
        {
            let _ = writeln!(
                err,
                "warning: {} does not accept images; dropping {} attachment(s)",
                self.model,
                images.len()
            );
            prompt.push_str(&format!(
                "\n[{} image attachment(s) omitted: model is text-only]",
                images.len()
            ));
            images.clear();
        }
        let (loop_config, tools) = self.build_loop();
        let cancel = Cancellation::new();
        let watcher = if watch_signals {
            let cancel = cancel.clone();
            Some(tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    cancel.cancel();
                }
            }))
        } else {
            None
        };
        stream_agent_with_history_cancel(
            self.provider.clone(),
            tools,
            loop_config,
            self.cwd.clone(),
            self.history.clone(),
            prompt,
            images,
            false,
            false,
            self.session.clone(),
            Some(self.config.clone()),
            None,
            cancel.clone(),
            out,
            err,
        )
        .await;
        if let Some(watcher) = watcher {
            watcher.abort();
        }
        if let Some(session) = &self.session {
            if let Ok(state) = session.state() {
                self.history = state.messages;
            }
        }
        if cancel.is_cancelled() {
            let _ = writeln!(err, "^C cancelled");
        }
    }

    fn switch_agent(&mut self, requested: &str) -> Result<(), String> {
        let selection = resolve_agent(&self.cwd, Some(requested))?;
        if let Some(provider) = &selection.provider {
            if provider != &self.provider_name {
                let registry = tipple_provider::ProviderRegistry::from_config(&self.config);
                match registry.resolve(provider) {
                    Ok(resolved) => {
                        self.provider = resolved;
                        self.provider_name = provider.clone();
                    }
                    Err(error) => return Err(format!("cannot switch provider: {error}")),
                }
            }
        }
        if let Some(model) = &selection.model {
            self.model = model.clone();
        }
        self.agent = crate::run::with_read_only(selection, self.read_only);
        if let (Some(session), Some(mode)) = (&self.session, Some(self.agent.name.clone())) {
            let _ = session.set_agent_mode(&mode);
        }
        Ok(())
    }

    async fn run_invocation<W: Write, E: Write>(
        &mut self,
        invocation: CommandInvocation,
        out: &mut W,
        err: &mut E,
        watch_signals: bool,
    ) {
        if let Some(agent) = invocation.agent.as_deref() {
            if let Err(error) = self.switch_agent(agent) {
                let _ = writeln!(err, "error: {error}");
                return;
            }
        }
        if let Some(model) = invocation.model.as_deref() {
            self.model = model.to_string();
        }
        self.run_turn(invocation.prompt, out, err, watch_signals)
            .await;
    }

    async fn compact_preview(&mut self, out: &mut dyn Write, _err: &mut dyn Write) {
        let (loop_config, tools) = self.build_loop();
        let mut agent = AgentLoop::new(self.provider.clone(), tools, loop_config, self.cwd.clone())
            .with_mcp_config(self.config.clone());
        if let Some(session) = &self.session {
            agent = agent.with_session(session.clone());
        }
        match agent.compaction_preview(&self.history) {
            Some(preview) => {
                let text = tipple_loop::format_preview(&preview, &self.history);
                let _ = write!(out, "{text}");
            }
            None => {
                let _ = writeln!(out, "(nothing to compact)");
            }
        }
    }

    async fn compact(&mut self, out: &mut dyn Write, err: &mut dyn Write) {
        self.compact_with_summary(out, err, None).await;
    }

    async fn compact_with_summary(
        &mut self,
        out: &mut dyn Write,
        err: &mut dyn Write,
        summary: Option<&str>,
    ) {
        let (loop_config, tools) = self.build_loop();
        let mut agent = AgentLoop::new(self.provider.clone(), tools, loop_config, self.cwd.clone())
            .with_mcp_config(self.config.clone());
        if let Some(session) = &self.session {
            agent = agent.with_session(session.clone());
        }
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let outcome = match summary {
            Some(text) => {
                agent
                    .compact_now_with_summary(&mut self.history, &sink, text)
                    .await
            }
            None => agent.compact_now(&mut self.history, &sink).await,
        };
        match outcome {
            Ok(outcome) if outcome.compacted => {
                let _ = writeln!(
                    out,
                    "(context compacted, saved {} tokens)",
                    outcome.saved_tokens
                );
            }
            Ok(_) => {
                let _ = writeln!(out, "(nothing to compact)");
            }
            Err(error) => {
                let friendly = tipple_tui::errors::classify_error(
                    &error.to_string(),
                    Some(&self.provider_name),
                );
                let _ = writeln!(err, "error: {}", friendly.one_line());
            }
        }
    }

    fn start_new_session(&mut self, out: &mut dyn Write, err: &mut dyn Write) {
        match self
            .store
            .create(self.cwd.display().to_string(), self.model.clone())
        {
            Ok(session) => {
                let _ = session.set_agent_mode(&self.agent.name);
                let _ = writeln!(out, "new session {}", session.id());
                self.session = Some(Arc::new(session));
                self.history.clear();
            }
            Err(error) => {
                let _ = writeln!(err, "error: cannot create session: {error}");
            }
        }
    }

    fn resume_session(&mut self, id: &str, out: &mut dyn Write, err: &mut dyn Write) {
        match self.store.resume(id) {
            Ok(state) => match self.store.open(id) {
                Ok(session) => {
                    self.session = Some(Arc::new(session));
                    self.history = repaired_history(state.messages);
                    if !state.model.trim().is_empty() {
                        self.model = state.model.clone();
                    }
                    if let Some(mode) = state.agent_mode.as_deref() {
                        if let Err(error) = self.switch_agent(mode) {
                            let _ = writeln!(err, "warning: {error}");
                        }
                    }
                    if let Some(session) = &self.session {
                        let _ = session.set_agent_mode(&self.agent.name);
                    }
                    let _ = writeln!(
                        out,
                        "resumed session {} ({} messages)",
                        id,
                        self.history.len()
                    );
                }
                Err(error) => {
                    let _ = writeln!(err, "error: cannot open session {id}: {error}");
                }
            },
            Err(error) => {
                let _ = writeln!(err, "error: cannot resume session {id}: {error}");
            }
        }
    }

    fn git_command<W: Write, E: Write>(&self, raw: &str, out: &mut W, err: &mut E) {
        use tipple_tools::git_ops;
        let tokens: Vec<&str> = raw.split_whitespace().collect();
        let command = tokens.first().copied().unwrap_or("status");
        let rest: Vec<String> = tokens
            .iter()
            .skip(1)
            .map(|value| value.to_string())
            .collect();
        let sanitized: Vec<String> = rest
            .iter()
            .filter(|value| *value != "--yes")
            .cloned()
            .collect();
        if git_ops::discover_repo(&self.cwd).is_none() {
            let _ = writeln!(err, "no git repository in {}", self.cwd.display());
            return;
        }
        let result: Result<String, String> = match command {
            "status" => git_ops::status(&self.cwd).map(|report| {
                let branch = report.branch.unwrap_or_else(|| "detached".to_string());
                let mut out = format!(
                    "{branch} · {} staged, {} unstaged, {} untracked\n",
                    report.staged, report.unstaged, report.untracked
                );
                for entry in report.entries {
                    out.push_str(&format!(" {} {}\n", entry.status, entry.path));
                }
                out
            }),
            "stage" | "add" => {
                if sanitized.len() >= 3 && sanitized[0] == "-p" {
                    let line = sanitized
                        .get(3)
                        .and_then(|value| value.parse::<usize>().ok());
                    git_ops::stage_hunk(
                        &self.cwd,
                        &sanitized[1],
                        sanitized[2].parse::<usize>().unwrap_or(0),
                        line,
                    )
                } else {
                    git_ops::stage_paths(&self.cwd, &sanitized)
                }
            }
            "unstage" | "reset" => git_ops::unstage_paths(&self.cwd, &sanitized),
            "discard" | "revert" => {
                let confirmed = rest.iter().any(|value| value == "--yes");
                if !confirmed {
                    Err("discard requires --yes to confirm".to_string())
                } else {
                    git_ops::discard_paths(&self.cwd, &sanitized)
                }
            }
            "commit" => {
                let amend = sanitized.iter().any(|value| value == "--amend");
                let staged_only = sanitized.iter().any(|value| value == "--staged-only");
                let message_parts: Vec<String> = sanitized
                    .iter()
                    .filter(|value| !matches!(value.as_str(), "--amend" | "--staged-only" | "-m"))
                    .cloned()
                    .collect();
                let message = if message_parts.is_empty() {
                    git_ops::status(&self.cwd)
                        .map(|report| git_ops::suggest_commit_message(&report.entries, amend))
                        .unwrap_or_else(|_| "Updated workspace".to_string())
                } else {
                    message_parts.join(" ")
                };
                git_ops::commit(&self.cwd, &message, amend, staged_only)
                    .map(|output| format!("commit: {message}\n{output}"))
            }
            "branch" | "branches" => {
                if sanitized.is_empty() {
                    git_ops::branches(&self.cwd).map(|branches| {
                        let mut out = String::new();
                        for branch in branches {
                            let marker = if branch.current { "*" } else { " " };
                            let track = if branch.ahead > 0 || branch.behind > 0 {
                                format!(" ↑{} ↓{}", branch.ahead, branch.behind)
                            } else {
                                String::new()
                            };
                            out.push_str(&format!("{marker} {}{track}\n", branch.name));
                        }
                        out
                    })
                } else {
                    match sanitized[0].as_str() {
                        "checkout" | "switch" => sanitized
                            .get(1)
                            .ok_or_else(|| "usage: /git branch checkout <name>".to_string())
                            .and_then(|name| git_ops::checkout_branch(&self.cwd, name)),
                        "create" => sanitized
                            .get(1)
                            .ok_or_else(|| "usage: /git branch create <name>".to_string())
                            .and_then(|name| git_ops::create_branch(&self.cwd, name)),
                        "delete" => sanitized
                            .get(1)
                            .ok_or_else(|| "usage: /git branch delete <name>".to_string())
                            .and_then(|name| git_ops::delete_branch(&self.cwd, name, false)),
                        name => git_ops::checkout_branch(&self.cwd, name),
                    }
                }
            }
            "stash" => match sanitized.first().map(String::as_str) {
                None | Some("list") => git_ops::stash_list(&self.cwd).map(|stashes| {
                    if stashes.is_empty() {
                        "no stashes\n".to_string()
                    } else {
                        stashes
                            .iter()
                            .map(|stash| format!("stash@{{{}}}: {}\n", stash.index, stash.message))
                            .collect()
                    }
                }),
                Some("push") => {
                    let message = sanitized.get(1).cloned();
                    git_ops::stash_push(&self.cwd, message.as_deref())
                }
                Some("pop") => git_ops::stash_pop(&self.cwd),
                Some("apply") => git_ops::stash_apply(
                    &self.cwd,
                    sanitized
                        .get(1)
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0),
                ),
                Some("drop") => git_ops::stash_drop(
                    &self.cwd,
                    sanitized
                        .get(1)
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0),
                ),
                Some(other) => Err(format!("unknown stash subcommand: {other}")),
            },
            "fetch" => git_ops::fetch(&self.cwd),
            "pull" => git_ops::pull(&self.cwd),
            "push" => git_ops::push(&self.cwd),
            "pr" => git_ops::create_pr(&self.cwd),
            "log" => {
                let limit = sanitized
                    .first()
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(10);
                git_ops::log_list(&self.cwd, limit).map(|commits| {
                    commits
                        .into_iter()
                        .map(|commit| {
                            format!(
                                "{} {} — {}\n",
                                &commit.hash[..7.min(commit.hash.len())],
                                commit.subject,
                                commit.author
                            )
                        })
                        .collect()
                })
            }
            "blame" => sanitized
                .first()
                .ok_or_else(|| "usage: /git blame <path>".to_string())
                .and_then(|path| {
                    git_ops::blame(&self.cwd, path, None, None).map(|lines| {
                        lines
                            .into_iter()
                            .map(|line| {
                                format!(
                                    "{} {} {}: {}\n",
                                    &line.hash[..7.min(line.hash.len())],
                                    line.author,
                                    line.line,
                                    line.text
                                )
                            })
                            .collect()
                    })
                }),
            "conflicts" => {
                let report = git_ops::conflict_report(&self.cwd);
                let mut text = String::new();
                if let Some(operation) = report.operation {
                    text.push_str(&format!("operation: {operation}\n"));
                }
                if report.conflicts.is_empty() {
                    text.push_str("no conflicts\n");
                } else {
                    for path in report.conflicts {
                        text.push_str(&format!(" {path}\n"));
                    }
                }
                Ok(text)
            }
            "resolve" => match (sanitized.first(), sanitized.get(1)) {
                (Some(side), Some(path)) => git_ops::resolve_conflict(&self.cwd, path, side),
                _ => Err("usage: /git resolve <ours|theirs> <path>".to_string()),
            },
            other => Err(format!("unknown git subcommand: {other}")),
        };
        match result {
            Ok(text) => {
                let _ = write!(out, "{text}");
                if !text.ends_with('\n') {
                    let _ = writeln!(out);
                }
            }
            Err(error) => {
                let _ = writeln!(err, "git error: {error}");
            }
        }
    }

    async fn handle_command<W: Write, E: Write>(
        &mut self,
        command: ChatCommand,
        out: &mut W,
        err: &mut E,
    ) -> bool {
        match command {
            ChatCommand::Empty => true,
            ChatCommand::Quit => false,
            ChatCommand::Prompt(text) => {
                self.run_turn(text, out, err, false).await;
                true
            }
            ChatCommand::Snippet(raw) => {
                let raw = raw.unwrap_or_default();
                let mut parts = raw.splitn(2, char::is_whitespace);
                let name = parts.next().unwrap_or("").trim();
                let args = parts.next().unwrap_or("").trim();
                let cwd = self.cwd.clone();
                let report = tipple_config::SnippetLoader::from_env(&cwd).load();
                if name.is_empty() {
                    let mut listing = String::new();
                    for snippet in &report.snippets {
                        listing.push_str(&format!("{}\t{}\n", snippet.name, snippet.description));
                    }
                    let _ = write!(out, "{listing}");
                    return true;
                }
                match report.get(name) {
                    Some(snippet) => {
                        let prompt = tipple_config::expand_snippet(snippet, args);
                        self.run_turn(prompt, out, err, false).await;
                    }
                    None => {
                        let _ = writeln!(
                            err,
                            "no snippet named `{}` (available: {})",
                            name,
                            report.names().join(", ")
                        );
                    }
                }
                true
            }
            ChatCommand::Model(Some(name)) => {
                self.model = name.trim().to_string();
                let _ = writeln!(out, "model set to {}", self.model);
                true
            }
            ChatCommand::Model(None) => {
                let _ = writeln!(out, "model: {}", self.model);
                true
            }
            ChatCommand::Agent(Some(name)) => {
                match self.switch_agent(name.trim()) {
                    Ok(()) => {
                        let _ = writeln!(out, "agent set to {}", self.agent.name);
                    }
                    Err(error) => {
                        let _ = writeln!(err, "error: {error}");
                    }
                }
                true
            }
            ChatCommand::Agent(None) => {
                let _ = writeln!(out, "agent: {}", self.agent.name);
                true
            }
            ChatCommand::CompactPreview => {
                self.compact_preview(out, err).await;
                true
            }
            ChatCommand::Compact => {
                self.compact(out, err).await;
                true
            }
            ChatCommand::CompactWithSummary(summary) => {
                self.compact_with_summary(out, err, Some(&summary)).await;
                true
            }
            ChatCommand::Pr(title) => {
                let raw = title.unwrap_or_default();
                let tokens: Vec<&str> = raw.split_whitespace().collect();
                if tokens
                    .first()
                    .map(|word| word.eq_ignore_ascii_case("narrative"))
                    .unwrap_or(false)
                {
                    let issue = tokens
                        .windows(2)
                        .find(|pair| pair[0] == "--issue")
                        .map(|pair| pair[1].to_string());
                    let base = tokens
                        .windows(2)
                        .find(|pair| pair[0] == "--base")
                        .map(|pair| pair[1].to_string());
                    let options = tipple_tools::NarrativeOptions {
                        base,
                        issue,
                        ..tipple_tools::NarrativeOptions::default()
                    };
                    match tipple_tools::build_narrative(&self.cwd, &options) {
                        Ok(narrative) => {
                            let _ = writeln!(out, "{}", tipple_tools::format_narrative(&narrative));
                        }
                        Err(error) => {
                            let _ = writeln!(err, "pr narrative error: {error}");
                        }
                    }
                    return true;
                }
                if tokens
                    .first()
                    .map(|word| word.eq_ignore_ascii_case("review"))
                    .unwrap_or(false)
                {
                    let number = tokens
                        .get(1)
                        .and_then(|value| value.trim_start_matches('#').parse::<u64>().ok());
                    let Some(number) = number else {
                        let _ = writeln!(
                            err,
                            "usage: /pr review <number> [--apply] [--max-comments N]"
                        );
                        return true;
                    };
                    let apply = tokens.contains(&"--apply");
                    let dry_run = tokens.contains(&"--dry-run");
                    let max_comments = tokens
                        .windows(2)
                        .find(|pair| pair[0] == "--max-comments")
                        .and_then(|pair| pair[1].parse::<usize>().ok());
                    let review = self.config.pr_review.clone();
                    let options = tipple_tools::PrReviewOptions {
                        repo: None,
                        max_comments: max_comments.unwrap_or(review.max_comments),
                        auto_apply: apply || (review.auto_apply && !dry_run),
                        ignore_users: review.ignore_users,
                        ignore_resolved: review.ignore_resolved,
                        request_review: review.request_review,
                    };
                    match tipple_tools::review_pr(&self.cwd, number, &options) {
                        Ok(report) => {
                            let _ =
                                writeln!(out, "{}", tipple_tools::format_review_report(&report));
                        }
                        Err(error) => {
                            let _ = writeln!(err, "pr review error: {error}");
                        }
                    }
                    return true;
                }
                let auto = self.config.auto_pr.clone();
                let options = tipple_tools::AutoPrOptions {
                    branch_prefix: auto.branch_prefix,
                    base: auto.base,
                    draft: auto.draft,
                    labels: auto.labels,
                    title: if raw.trim().is_empty() {
                        None
                    } else {
                        Some(raw.clone())
                    },
                    ..tipple_tools::AutoPrOptions::default()
                };
                match tipple_tools::create_auto_pr(&self.cwd, &options) {
                    Ok(report) => {
                        let _ = writeln!(out, "{}", tipple_tools::format_report(&report));
                    }
                    Err(error) => {
                        let _ = writeln!(err, "pr error: {error}");
                    }
                }
                true
            }
            ChatCommand::Ci(raw) => {
                let tokens: Vec<String> = raw
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(str::to_string)
                    .collect();
                let number = tokens
                    .iter()
                    .find(|token| {
                        !token.starts_with("--")
                            && token.trim_start_matches('#').parse::<u64>().is_ok()
                    })
                    .and_then(|token| token.trim_start_matches('#').parse::<u64>().ok());
                let Some(number) = number else {
                    let _ = writeln!(err, "usage: /ci watch <number> [--once] [--no-fix]");
                    return true;
                };
                let once = tokens.iter().any(|token| token == "--once");
                let fix = !tokens.iter().any(|token| token == "--no-fix");
                let mut options = tipple_tools::CiWatchOptions::from_config(&self.config.ci_watch);
                options.once = once;
                options.fix = fix;
                let mut lines: Vec<String> = Vec::new();
                let result =
                    tipple_tools::watch_loop(&self.cwd, number, &options, &mut |name, value| {
                        match name {
                            "ci/status" => {
                                let state = value
                                    .get("state")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("unknown");
                                lines.push(format!("ci: PR #{number} checks {state}"));
                            }
                            "ci/fix" => {
                                let message = value
                                    .get("message")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("");
                                lines.push(format!("ci: fix: {message}"));
                            }
                            _ => {}
                        }
                    });
                for line in &lines {
                    let _ = writeln!(out, "{line}");
                }
                match result {
                    Ok(report) => {
                        let _ = writeln!(out, "{}", tipple_tools::format_ci_report(&report));
                    }
                    Err(error) => {
                        let _ = writeln!(err, "ci watch error: {error}");
                    }
                }
                true
            }
            ChatCommand::Issue(raw) => {
                let raw = raw.unwrap_or_default();
                let tokens: Vec<&str> = raw.split_whitespace().collect();
                let options = tipple_tools::IssueTrackerOptions::from_config(&self.config.issues);
                match tokens
                    .first()
                    .map(|token| token.to_ascii_lowercase())
                    .as_deref()
                {
                    None => {
                        let _ = writeln!(
                            err,
                            "usage: /issue <n> | /issue list [query] | /issue create <title>"
                        );
                    }
                    Some("list") => {
                        let query = tokens[1..].join(" ");
                        let query = if query.trim().is_empty() {
                            None
                        } else {
                            Some(query)
                        };
                        match tipple_tools::list_issues(&self.cwd, query.as_deref(), &options).await
                        {
                            Ok(issues) => {
                                let _ =
                                    writeln!(out, "{}", tipple_tools::format_issue_list(&issues));
                            }
                            Err(error) => {
                                let _ = writeln!(err, "issue error: {error}");
                            }
                        }
                    }
                    Some("create") => {
                        let title = tokens[1..].join(" ");
                        if title.trim().is_empty() {
                            let _ = writeln!(err, "usage: /issue create <title>");
                            return true;
                        }
                        match tipple_tools::create_issue(&self.cwd, &title, "", &[], &options).await
                        {
                            Ok(issue) => {
                                let _ = writeln!(
                                    out,
                                    "created issue {}",
                                    issue.url.unwrap_or(issue.id)
                                );
                            }
                            Err(error) => {
                                let _ = writeln!(err, "issue error: {error}");
                            }
                        }
                    }
                    Some(id) => {
                        let id = id.trim_start_matches('#');
                        match tipple_tools::get_issue(&self.cwd, id, &options).await {
                            Ok(detail) => {
                                let text = tipple_tools::format_issue_detail(&detail);
                                let _ = writeln!(out, "{text}");
                                self.history
                                    .push(Message::user(format!("Issue context:\n{text}")));
                            }
                            Err(error) => {
                                let _ = writeln!(err, "issue error: {error}");
                            }
                        }
                    }
                }
                true
            }
            ChatCommand::CommitStyle(raw) => {
                let raw = raw.unwrap_or_default();
                match tipple_tools::learn_from_repo(&self.cwd, 0) {
                    Ok(style) => {
                        if raw.trim().eq_ignore_ascii_case("write") {
                            match style.suggested_template.clone() {
                                Some(template) => {
                                    match tipple_tools::write_convention(&self.cwd, &template) {
                                        Ok(message) => {
                                            let _ = writeln!(out, "{message}");
                                        }
                                        Err(error) => {
                                            let _ = writeln!(err, "commit-style error: {error}");
                                        }
                                    }
                                }
                                None => {
                                    let _ = writeln!(
                                        err,
                                        "commit-style: no dominant subject pattern to write"
                                    );
                                }
                            }
                        } else {
                            let _ = write!(out, "{}", tipple_tools::format_style(&style));
                        }
                    }
                    Err(error) => {
                        let _ = writeln!(err, "commit-style error: {error}");
                    }
                }
                true
            }
            ChatCommand::Commit(raw) => {
                let raw = raw.unwrap_or_default();
                let mut options = tipple_tools::CommitOptions::from_config(&self.config.commit);
                let mut words: Vec<&str> = Vec::new();
                for token in raw.split_whitespace() {
                    match token {
                        "--all" | "-a" => options.stage_all = true,
                        "--allow-secrets" => options.allow_secrets = true,
                        other => words.push(other),
                    }
                }
                let message = if words.is_empty() {
                    None
                } else {
                    Some(words.join(" "))
                };
                match tipple_tools::commit_changes(&self.cwd, message.as_deref(), &options) {
                    Ok(outcome) if outcome.blocked => {
                        let _ = write!(err, "{}", tipple_tools::format_commit_outcome(&outcome));
                    }
                    Ok(outcome) => {
                        let _ = write!(out, "{}", tipple_tools::format_commit_outcome(&outcome));
                    }
                    Err(error) => {
                        let _ = writeln!(err, "commit error: {error}");
                    }
                }
                true
            }
            ChatCommand::Signing(raw) => {
                let raw = raw.unwrap_or_default();
                let tokens: Vec<&str> = raw.split_whitespace().collect();
                let result = match tokens.first().copied() {
                    None | Some("status") => tipple_tools::signing_status(&self.cwd)
                        .map(|status| tipple_tools::format_signing_status(&status)),
                    Some("setup") => {
                        let format = tokens.get(1).copied().unwrap_or("ssh");
                        let key = tokens.get(2).copied();
                        match format {
                            "ssh" => tipple_tools::setup_ssh_signing(&self.cwd, key, None)
                                .map(|status| tipple_tools::format_signing_status(&status)),
                            "gpg" | "openpgp" => match key {
                                Some(key) => tipple_tools::setup_gpg_signing(&self.cwd, key)
                                    .map(|status| tipple_tools::format_signing_status(&status)),
                                None => Err("usage: /signing setup gpg <key-id>".to_string()),
                            },
                            other => {
                                Err(format!("unknown signing format `{other}` (use ssh or gpg)"))
                            }
                        }
                    }
                    Some(other) => Err(format!(
                        "unknown /signing action `{other}` (use status or setup)"
                    )),
                };
                match result {
                    Ok(text) => {
                        let _ = write!(out, "{text}");
                    }
                    Err(error) => {
                        let _ = writeln!(err, "signing error: {error}");
                    }
                }
                true
            }
            ChatCommand::Protect(raw) => {
                let raw = raw.unwrap_or_default();
                let branch = raw.trim();
                let branch = if branch.is_empty() {
                    None
                } else {
                    Some(branch.to_string())
                };
                match tipple_tools::branch_protection(&self.cwd, branch.as_deref(), None) {
                    Ok(status) => {
                        let _ = write!(out, "{}", tipple_tools::format_protection(&status));
                    }
                    Err(error) => {
                        let _ = writeln!(err, "protect error: {error}");
                    }
                }
                true
            }
            ChatCommand::Audit(raw) => {
                let raw = raw.unwrap_or_default();
                let tokens: Vec<&str> = raw.split_whitespace().collect();
                let timeout = self.config.tools.audit.timeout;
                if tokens.contains(&"--fix") {
                    match tipple_tools::audit::run_audit_fix(&self.cwd, timeout).await {
                        Ok(value) => {
                            let text = tipple_tools::audit::format_audit_fix(&value);
                            if value
                                .get("ok")
                                .and_then(serde_json::Value::as_bool)
                                .unwrap_or(false)
                            {
                                let _ = writeln!(out, "{text}");
                            } else {
                                let _ = writeln!(err, "{text}");
                            }
                        }
                        Err(error) => {
                            let _ = writeln!(err, "audit error: {error}");
                        }
                    }
                    return true;
                }
                let override_command = if tokens.is_empty() {
                    None
                } else {
                    Some(tokens.join(" "))
                };
                let command = override_command.or_else(|| {
                    if self.config.tools.audit.command.trim().is_empty() {
                        None
                    } else {
                        Some(self.config.tools.audit.command.clone())
                    }
                });
                match tipple_tools::audit::run_audit(&self.cwd, command.as_deref(), timeout).await {
                    Ok(value) => {
                        let text = tipple_tools::audit::format_audit_report(&value);
                        if value
                            .get("ok")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false)
                        {
                            let _ = writeln!(out, "{text}");
                        } else {
                            let _ = writeln!(err, "{text}");
                        }
                    }
                    Err(error) => {
                        let _ = writeln!(err, "audit error: {error}");
                    }
                }
                true
            }
            ChatCommand::Git(args) => {
                self.git_command(args.as_deref().unwrap_or("status"), out, err);
                true
            }
            ChatCommand::Sessions => {
                match self.store.list() {
                    Ok(summaries) => {
                        let _ = write!(out, "{}", crate::format_sessions(&summaries));
                    }
                    Err(error) => {
                        let _ = writeln!(err, "error: cannot list sessions: {error}");
                    }
                }
                true
            }
            ChatCommand::Subagents => {
                match self.store.list() {
                    Ok(summaries) => {
                        let parent_id = self
                            .session
                            .as_ref()
                            .map(|session| session.id().to_string());
                        let children: Vec<tipple_session::SessionSummary> = summaries
                            .into_iter()
                            .filter(|summary| match &parent_id {
                                Some(id) => summary.parent_id.as_deref() == Some(id.as_str()),
                                None => summary.parent_id.is_some(),
                            })
                            .collect();
                        if children.is_empty() {
                            let _ = writeln!(out, "no subagent sessions");
                        } else {
                            let _ = write!(out, "{}", crate::format_sessions(&children));
                        }
                    }
                    Err(error) => {
                        let _ = writeln!(err, "error: cannot list sessions: {error}");
                    }
                }
                true
            }
            ChatCommand::Resume(None) => {
                let _ = writeln!(err, "usage: /resume <id> (list sessions with /sessions)");
                true
            }
            ChatCommand::Resume(Some(id)) => {
                self.resume_session(id.trim(), out, err);
                true
            }
            ChatCommand::New => {
                self.start_new_session(out, err);
                true
            }
            ChatCommand::Fork(label) => {
                let Some(session) = self.session.clone() else {
                    let _ = writeln!(err, "error: no active session to fork");
                    return true;
                };
                match self
                    .store
                    .fork_session(session.id(), None, label.as_deref())
                {
                    Ok(fork) => {
                        let new_id = fork.session.id().to_string();
                        let state = fork.session.state().ok();
                        self.history = state.map(|value| value.messages).unwrap_or_default();
                        let _ = fork.session.set_agent_mode(&self.agent.name);
                        self.session = Some(Arc::new(fork.session));
                        let _ = writeln!(
                            out,
                            "forked {} -> {new_id} [{}] at turn {} ({} messages); now on fork",
                            session.id(),
                            fork.label,
                            fork.at_turn,
                            fork.kept_messages
                        );
                    }
                    Err(error) => {
                        let _ = writeln!(err, "error: cannot fork: {error}");
                    }
                }
                true
            }
            ChatCommand::Forks => {
                let Some(session) = self.session.clone() else {
                    let _ = writeln!(err, "error: no active session");
                    return true;
                };
                match self.store.forks_of(session.id()) {
                    Ok(forks) => {
                        let _ = write!(
                            out,
                            "{}",
                            crate::format_forks(&self.store, session.id(), &forks)
                        );
                    }
                    Err(error) => {
                        let _ = writeln!(err, "error: cannot list forks: {error}");
                    }
                }
                true
            }
            ChatCommand::Compare(a, b) => {
                if a.is_empty() || b.is_empty() {
                    let _ = writeln!(err, "usage: /compare <session-a> <session-b>");
                    return true;
                }
                match crate::format_compare(&self.store, &a, &b) {
                    Ok(text) => {
                        let _ = write!(out, "{text}");
                    }
                    Err(error) => {
                        let _ = writeln!(err, "error: cannot compare: {error}");
                    }
                }
                true
            }
            ChatCommand::Help => {
                let _ = write!(out, "{CHAT_HELP}");
                true
            }
            ChatCommand::Unknown(name) => {
                let _ = writeln!(err, "unknown command: /{name} (try /help)");
                true
            }
        }
    }
}

pub async fn run_chat_loop<R: BufRead, W: Write, E: Write>(
    runtime: &mut ChatRuntime,
    input: &mut R,
    out: &mut W,
    err: &mut E,
    watch_signals: bool,
) -> i32 {
    let mut watcher = tipple_config::ConfigWatcher::new();
    loop {
        let line = match read_prompt(input, out) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(error) => {
                let _ = writeln!(err, "error: cannot read input: {error}");
                return 1;
            }
        };
        match watcher.poll() {
            tipple_config::ReloadOutcome::Unchanged => {}
            tipple_config::ReloadOutcome::Reloaded(loaded) => {
                runtime.apply_config(loaded.config);
                let _ = writeln!(out, "[config reloaded]");
            }
            tipple_config::ReloadOutcome::Invalid(message) => {
                let _ = writeln!(err, "config reload failed: {message}");
            }
        }
        let command = parse_chat_input(&line);
        if let ChatCommand::Prompt(prompt) = &command {
            runtime
                .run_turn(prompt.clone(), out, err, watch_signals)
                .await;
            continue;
        }
        if let ChatCommand::Unknown(_) = &command {
            match runtime.commands.resolve(&line) {
                Ok(Some(invocation)) => {
                    runtime
                        .run_invocation(invocation, out, err, watch_signals)
                        .await;
                }
                Ok(None) => {
                    let _ = writeln!(err, "unknown command (try /help)");
                }
                Err(error) => {
                    let _ = writeln!(err, "tipple chat: {error} (try /help)");
                }
            }
            continue;
        }
        let keep_going = runtime.handle_command(command, out, err).await;
        if !keep_going {
            break;
        }
    }
    0
}

pub fn initial_agent(
    cwd: &std::path::Path,
    requested: Option<&str>,
) -> Result<AgentSelection, String> {
    resolve_agent(cwd, requested)
}

pub fn default_max_turns(max_turns: Option<usize>) -> usize {
    max_turns.unwrap_or(DEFAULT_MAX_TURNS)
}

fn repaired_history(mut messages: Vec<Message>) -> Vec<Message> {
    tipple_session::repair_interrupted(&mut messages);
    messages
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use std::collections::VecDeque;
    use std::io::Cursor;
    use std::sync::Mutex;
    use tipple_provider::{
        ChatRequest, ChatStream, ModelInfo, ProviderError, StopReason, StreamEvent, TokenUsage,
    };

    struct MockProvider {
        events: Mutex<VecDeque<Result<StreamEvent, ProviderError>>>,
    }

    impl MockProvider {
        fn new(reply: &str) -> Self {
            Self {
                events: Mutex::new(
                    vec![
                        Ok(StreamEvent::TextDelta {
                            text: reply.to_string(),
                        }),
                        Ok(StreamEvent::Usage(TokenUsage {
                            input_tokens: 10,
                            output_tokens: 5,
                            cache_creation_input_tokens: 0,
                            cache_read_input_tokens: 0,
                        })),
                        Ok(StreamEvent::Done {
                            stop_reason: StopReason::EndTurn,
                        }),
                    ]
                    .into(),
                ),
            }
        }
    }

    #[async_trait::async_trait]
    impl Provider for MockProvider {
        fn name(&self) -> &str {
            "mock"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(vec![ModelInfo::new("mock-1", "mock", 8192)])
        }

        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            let events: Vec<Result<StreamEvent, ProviderError>> =
                self.events.lock().unwrap().drain(..).collect();
            Ok(Box::pin(stream::iter(events)))
        }
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn test_runtime(reply: &str) -> (ChatRuntime, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tipple-chat-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let store = SessionStore::new(&dir);
        let session = Arc::new(store.create("/tmp", "mock-1").unwrap());
        let agent = resolve_agent(std::path::Path::new("."), None).unwrap();
        let runtime = ChatRuntime {
            config: Config::default(),
            cwd: std::path::PathBuf::from("."),
            provider_name: "mock".to_string(),
            provider: Arc::new(MockProvider::new(reply)),
            model: "mock-1".to_string(),
            max_turns: DEFAULT_MAX_TURNS,
            read_only: false,
            agent,
            commands: CommandResolver::default(),
            store,
            session: Some(session),
            history: Vec::new(),
        };
        (runtime, dir)
    }

    #[test]
    fn fork_chat_commands_parse() {
        assert_eq!(
            parse_chat_input("/fork alt"),
            ChatCommand::Fork(Some("alt".to_string()))
        );
        assert_eq!(parse_chat_input("/fork"), ChatCommand::Fork(None));
        assert_eq!(parse_chat_input("/forks"), ChatCommand::Forks);
        assert_eq!(
            parse_chat_input("/compare abc def"),
            ChatCommand::Compare("abc".to_string(), "def".to_string())
        );
        assert_eq!(
            parse_chat_input("/compare abc"),
            ChatCommand::Compare(String::new(), String::new())
        );
    }

    #[test]
    fn chat_help_lists_supported_flags_and_subcommands() {
        for needle in [
            "/compact [preview]",
            "conflicts/resolve",
            "/pr review <n> [--apply] [--dry-run] [--max-comments N]",
            "/commit [message] [--all] [--allow-secrets]",
            "/commit-style [write]",
            "/signing [status|setup ssh [key]|setup gpg <key>]",
            "/snippet [name]",
        ] {
            assert!(CHAT_HELP.contains(needle), "missing from /help: {needle}");
        }
    }

    #[test]
    fn parses_slash_commands_and_prompts() {
        assert_eq!(parse_chat_input("   "), ChatCommand::Empty);
        assert_eq!(
            parse_chat_input("hello"),
            ChatCommand::Prompt("hello".to_string())
        );
        assert_eq!(
            parse_chat_input("/model gpt-5"),
            ChatCommand::Model(Some("gpt-5".to_string()))
        );
        assert_eq!(parse_chat_input("/model"), ChatCommand::Model(None));
        assert_eq!(
            parse_chat_input("/agent plan"),
            ChatCommand::Agent(Some("plan".to_string()))
        );
        assert_eq!(
            parse_chat_input("/compact edited summary"),
            ChatCommand::CompactWithSummary("edited summary".to_string())
        );
        assert_eq!(parse_chat_input("/compact"), ChatCommand::Compact);
        assert_eq!(
            parse_chat_input("/compact preview"),
            ChatCommand::CompactPreview
        );
        assert_eq!(
            parse_chat_input("/snippet tests src/lib.rs"),
            ChatCommand::Snippet(Some("tests src/lib.rs".to_string()))
        );
        assert_eq!(parse_chat_input("/snippets"), ChatCommand::Snippet(None));
        assert_eq!(parse_chat_input("/sessions"), ChatCommand::Sessions);
        assert_eq!(parse_chat_input("/subagents"), ChatCommand::Subagents);
        assert_eq!(parse_chat_input("/subagent"), ChatCommand::Subagents);
        assert_eq!(
            parse_chat_input("/resume abc123"),
            ChatCommand::Resume(Some("abc123".to_string()))
        );
        assert_eq!(parse_chat_input("/new"), ChatCommand::New);
        assert_eq!(parse_chat_input("/help"), ChatCommand::Help);
        assert_eq!(
            parse_chat_input("/pr review 42 --apply"),
            ChatCommand::Pr(Some("review 42 --apply".to_string()))
        );
        assert_eq!(
            parse_chat_input("/ci watch 9 --once"),
            ChatCommand::Ci(Some("watch 9 --once".to_string()))
        );
        assert_eq!(
            parse_chat_input("/issue 7"),
            ChatCommand::Issue(Some("7".to_string()))
        );
        assert_eq!(
            parse_chat_input("/audit --fix"),
            ChatCommand::Audit(Some("--fix".to_string()))
        );
        assert_eq!(parse_chat_input("/audit"), ChatCommand::Audit(None));
        assert_eq!(parse_chat_input("/quit"), ChatCommand::Quit);
        assert_eq!(
            parse_chat_input("/bogus"),
            ChatCommand::Unknown("bogus".to_string())
        );
    }

    #[test]
    fn reads_multiline_input_with_backslash_and_code_fence() {
        assert!(needs_continuation("first line \\"));
        assert!(!needs_continuation("plain text"));
        assert!(needs_continuation("```rust\nfn main() {}"));
        let mut input = Cursor::new(b"line one \\\nline two\n".to_vec());
        let mut out: Vec<u8> = Vec::new();
        let text = read_prompt(&mut input, &mut out).unwrap().unwrap();
        assert_eq!(text, "line one \nline two");
        assert!(String::from_utf8(out).unwrap().contains(PROMPT.trim()));

        let mut input = Cursor::new(b"```rust\nfn main() {}\n```\n".to_vec());
        let mut out: Vec<u8> = Vec::new();
        let text = read_prompt(&mut input, &mut out).unwrap().unwrap();
        assert_eq!(text, "```rust\nfn main() {}\n```");
    }

    #[test]
    fn scripted_chat_through_mock_provider_streams_and_exits_cleanly() {
        let (mut runtime, dir) = test_runtime("hello from piped mock");
        let mut input = Cursor::new(b"hi there\n/model mock-2\n/quit\n".to_vec());
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let code = block_on(run_chat_loop(
            &mut runtime,
            &mut input,
            &mut out,
            &mut err,
            false,
        ));
        assert_eq!(code, 0);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("› "));
        assert!(text.contains("hello from piped mock"));
        assert!(text.contains("1 turns"));
        assert!(text.contains("10 in / 5 out tokens"));
        assert!(text.contains("model set to mock-2"));
        assert!(String::from_utf8(err).unwrap().is_empty());
        let session = runtime.session.as_ref().unwrap();
        assert!(runtime.store.session_path(session.id()).is_file());
        let state = session.state().unwrap();
        assert_eq!(state.messages.len(), 2);
        assert_eq!(state.messages[0].text(), "hi there");
        assert!(state.messages[1].text().contains("hello from piped mock"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_resolves_custom_slash_command_prompt_and_overrides() {
        let (mut runtime, dir) = test_runtime("from command");
        runtime.commands = CommandResolver::from_templates(vec![tipple_config::CommandTemplate {
            name: "review".to_string(),
            description: "review code".to_string(),
            agent: Some("plan".to_string()),
            model: Some("mock-2".to_string()),
            template: "Review $1 carefully: $ARGUMENTS".to_string(),
            source: std::path::PathBuf::from("/tmp/review.md"),
        }]);
        let mut input = Cursor::new(
            b"/review src/main.rs
/quit
"
            .to_vec(),
        );
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let code = block_on(run_chat_loop(
            &mut runtime,
            &mut input,
            &mut out,
            &mut err,
            false,
        ));
        assert_eq!(code, 0);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("from command"));
        assert_eq!(runtime.model, "mock-2");
        assert_eq!(runtime.agent.name, "plan");
        let session = runtime.session.as_ref().unwrap();
        let state = session.state().unwrap();
        assert_eq!(
            state.messages[0].text(),
            "Review src/main.rs carefully: src/main.rs"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn review_change_blocking_collects_hunk_choices() {
        let change = PendingChange {
            tool: "write".to_string(),
            path: "a.txt".to_string(),
            full_path: "/tmp/a.txt".to_string(),
            old_content: "a\nb\n".to_string(),
            new_content: "a\nB\nc\n".to_string(),
            hunks: vec![
                tipple_tools::PendingHunk {
                    old_start: 1,
                    new_start: 1,
                    old_lines: vec!["b".to_string()],
                    new_lines: vec!["B".to_string()],
                },
                tipple_tools::PendingHunk {
                    old_start: 2,
                    new_start: 2,
                    old_lines: vec![],
                    new_lines: vec!["c".to_string()],
                },
            ],
        };
        let mut input = Cursor::new(b"e\nEDITED\n.\nr\n".to_vec());
        let mut out: Vec<u8> = Vec::new();
        let response = review_change_blocking(&change, &mut input, &mut out);
        assert!(response.accepted);
        assert_eq!(
            response.choices,
            vec![HunkChoice::Edit("EDITED".to_string()), HunkChoice::Reject]
        );
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("hunk 1/2"));
        assert!(text.contains("-b"));
        assert!(text.contains("+B"));
    }

    #[test]
    fn commit_slash_command_parses() {
        assert!(matches!(
            parse_chat_input("/commit fix parser"),
            ChatCommand::Commit(Some(_))
        ));
        assert!(matches!(
            parse_chat_input("/commit"),
            ChatCommand::Commit(None)
        ));
    }

    #[test]
    fn git_slash_commands_stage_commit_and_create_branch() {
        let (mut runtime, dir) = test_runtime("unused");
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "git {:?} failed", args);
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        runtime.cwd = repo.clone();
        let mut input = Cursor::new(
            b"/git status\n/git stage a.txt\n/git commit Initial commit\n/git branch create feature\n/git log 5\n/quit\n"
                .to_vec(),
        );
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let code = block_on(run_chat_loop(
            &mut runtime,
            &mut input,
            &mut out,
            &mut err,
            false,
        ));
        assert_eq!(code, 0);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("a.txt"));
        assert!(text.contains("Initial commit"));
        assert!(String::from_utf8(err).unwrap().is_empty());
        let branches = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["branch", "--list"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&branches.stdout).contains("feature"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_exits_cleanly_on_eof_and_supports_resume_command() {
        let (mut runtime, dir) = test_runtime("first reply");
        let old_id = runtime.session.as_ref().unwrap().id().to_string();
        let mut input = Cursor::new(b"first\n".to_vec());
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        assert_eq!(
            block_on(run_chat_loop(
                &mut runtime,
                &mut input,
                &mut out,
                &mut err,
                false
            )),
            0
        );
        let out_text = String::from_utf8(out).unwrap();
        assert!(out_text.contains("first reply"));

        let second_store = SessionStore::new(&dir);
        let new_session = Arc::new(second_store.create("/tmp", "mock-1").unwrap());
        let mut runtime2 = ChatRuntime {
            config: Config::default(),
            cwd: std::path::PathBuf::from("."),
            provider_name: "mock".to_string(),
            provider: Arc::new(MockProvider::new("unused")),
            model: "mock-1".to_string(),
            max_turns: DEFAULT_MAX_TURNS,
            read_only: false,
            agent: resolve_agent(std::path::Path::new("."), None).unwrap(),
            commands: CommandResolver::default(),
            store: second_store,
            session: Some(new_session),
            history: Vec::new(),
        };
        let mut input = Cursor::new(format!("/resume {old_id}\n/help\n").into_bytes());
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        assert_eq!(
            block_on(run_chat_loop(
                &mut runtime2,
                &mut input,
                &mut out,
                &mut err,
                false
            )),
            0
        );
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains(&format!("resumed session {old_id}")));
        assert!(text.contains("/model <name>"));
        assert_eq!(runtime2.session.as_ref().unwrap().id(), old_id);
        assert_eq!(runtime2.history.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn surface_qa_chat_commands_run_without_panicking() {
        let (mut runtime, dir) = test_runtime("qa reply");
        let id = runtime.session.as_ref().unwrap().id().to_string();
        let script = format!(
            "/help\n/model\n/agent\n/agent plan\n/agent general\n/compact\n/commit-style\n/sessions\n/subagent\n/snippet\n/snippet explain what is this\n/fork qa-fork\n/forks\n/new\n/resume {id}\n/quit\n"
        );
        let mut input = Cursor::new(script.into_bytes());
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let code = block_on(run_chat_loop(
            &mut runtime,
            &mut input,
            &mut out,
            &mut err,
            false,
        ));
        assert_eq!(code, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resumed_history_repairs_dangling_tool_calls() {
        let dangling = vec![
            Message::user("list files"),
            Message::new(
                tipple_provider::Role::Assistant,
                vec![tipple_provider::Content::tool_use(
                    "call_1",
                    "shell",
                    serde_json::json!({"command": "ls"}),
                )],
            ),
        ];
        let repaired = repaired_history(dangling);
        assert_eq!(repaired.len(), 3);
        let last = repaired.last().unwrap();
        assert_eq!(last.role, tipple_provider::Role::Tool);
        match &last.content[0] {
            tipple_provider::Content::ToolResult {
                tool_use_id,
                is_error,
                content,
                ..
            } => {
                assert_eq!(tool_use_id, "call_1");
                assert!(*is_error);
                assert!(content.contains("interrupted"));
            }
            other => panic!("unexpected block: {other:?}"),
        }
        assert_eq!(repaired_history(repaired).len(), 3);
    }
}
