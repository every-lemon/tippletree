use crate::canvas::Line;
use crate::canvas::Rect;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::errors::FriendlyError;
use crate::fileopen::FileRef;
use crate::i18n::Language;
use crate::keymap::{Action, Keymap};
use crate::mentions::{active_mention_token, fuzzy_filter, replace_mention_token};
use crate::search::{group_matches, SearchGroup, SearchMatch, SearchOutput};
use crate::theme::{theme_by_name, theme_count, theme_index, theme_name_at, Theme, DEFAULT_THEME};

pub const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub const SPINNER_FRAME_MS: u64 = 80;
pub const CURSOR_BLINK_MS: u64 = 500;
pub const SHIMMER_PERIOD_MS: u64 = 2000;
pub const ACTIVE_FRAME_MS: u64 = 33;
pub const IDLE_FRAME_MS: u64 = 250;
pub const OVERLAY_ANIM_MS: u64 = 150;
pub const SPLASH_ANIM_MS: u64 = 1800;
pub const COMPLETION_FLOURISH_MS: u64 = 600;
pub const PULSE_PERIOD_MS: u64 = 900;

pub const DEFAULT_SIDEBAR_WIDTH: u16 = 38;
pub const SIDEBAR_MIN_WIDTH: u16 = 100;
pub const SIDEBAR_MIN_PANE: u16 = 20;
pub const SIDEBAR_MAX_PANE: u16 = 60;

pub const BUILTIN_AGENTS: [(&str, &str); 4] = [
    ("general", "Full read/write agent"),
    ("plan", "Read-only planning agent"),
    ("explore", "Read-only exploration agent"),
    ("testgen", "Coverage-guided test-generation agent"),
];

pub const LONG_TURN_MS: u64 = 1500;

pub const COMMANDS: &[(&str, &str)] = &[
    (
        "/agent",
        "Switch agent mode (general, plan, explore, testgen)",
    ),
    ("/usage", "Show usage totals from the ledger"),
    ("/cwd", "Switch workspace directory"),
    ("/memory", "Show, add, or remove saved memory entries"),
    ("/permissions", "Review and edit tool permission rules"),
    ("/skill", "Run a skill by name (prompts when omitted)"),
    ("/checkpoints", "Browse and revert file checkpoints"),
    ("/copy", "Copy the last assistant reply"),
    (
        "/explain",
        "Explain selected text, the draft, or the last command",
    ),
    ("/undo", "Revert the most recent checkpoint"),
    ("/tool", "Expand the last tool output"),
    (
        "/export",
        "Write the transcript as markdown or HTML (`/export html`)",
    ),
    ("/diff", "Open the diff panel for workspace changes"),
    ("/diff-review", "Review applied edits hunk by hunk"),
    ("/git", "Git actions: status, stage, branch, commit, stash"),
    ("/pr", "Commit, push, and open a pull request"),
    ("/ci", "Watch pull request CI checks and attempt fixes"),
    ("/issue", "Load a tracker issue into context"),
    ("/commit", "Scan staged changes for secrets and commit"),
    ("/audit", "Audit dependencies for known vulnerabilities"),
    (
        "/compact",
        "Compact the conversation now (`preview` shows the summary plan, or pass your own summary text to pin it)",
    ),
    ("/model", "Switch the active model"),
    ("/sessions", "New fetch, resume, or delete sessions"),
    ("/new", "Start a new session"),
    ("/fork", "Fork the current session into a new branch"),
    ("/settings", "Open the settings overlay"),
    ("/find", "Search the transcript"),
    ("/edit", "Edit and resend the last user message"),
    ("/open", "Open a workspace file in the editor"),
    ("/search", "Search workspace file contents"),
    ("/rewind", "Rewind to an earlier user message"),
    (
        "/theme",
        "Pick a theme by name, browse with `picker`, edit with `editor`, or cycle",
    ),
    (
        "/images",
        "Preview the attached PNG inline with kitty or sixel",
    ),
    (
        "/language",
        "Show or set the interface language (en, es, de, fr)",
    ),
    (
        "/screen-reader",
        "Toggle screen reader mode (high contrast, reduced motion, announcements)",
    ),
    ("/mouse", "Toggle mouse capture"),
    ("/animations", "Toggle reduced motion"),
    ("/clear", "Clear the transcript"),
    (
        "/status",
        "Show session id, model, tokens, cwd, and queued approvals",
    ),
    ("/help", "Show keys and commands"),
    ("/quit", "Exit Tipple"),
    ("/stack", "Stacked branches: create, restack, submit, list"),
    (
        "/cherry-pick",
        "Cherry-pick commits onto the current branch",
    ),
    (
        "/bisect",
        "Bisect history with a test command to find the culprit",
    ),
];

fn env_flag(name: &str) -> bool {
    match std::env::var(name) {
        Ok(value) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "off" | "false" | "no"
        ),
        Err(_) => false,
    }
}

fn screen_reader_from_env() -> bool {
    env_flag("TIPPLE_TREE_SCREEN_READER") || env_flag("TIPPLETREE_SCREEN_READER")
}

fn no_color_from_env() -> bool {
    std::env::var("NO_COLOR")
        .map(|value| !value.is_empty())
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    Tool,
    System,
    Divider,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    pub name: String,
    pub summary: String,
    pub status: ToolStatus,
    pub output: String,
    pub expanded: bool,
    pub started_ms: u64,
    pub checkpoint_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentPart {
    pub id: String,
    pub text: String,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Reasoning(String),
    Tool(ToolCall),
    Subagent(SubagentPart),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
    pub streaming: bool,
    pub timestamp: u64,
}

impl Message {
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Self {
            role,
            parts: vec![Part::Text(text.into())],
            streaming: false,
            timestamp: now_millis(),
        }
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for part in &self.parts {
            if let Part::Text(text) = part {
                out.push_str(text);
            }
        }
        out
    }

    pub fn reasoning(&self) -> String {
        let mut out = String::new();
        for part in &self.parts {
            if let Part::Reasoning(text) = part {
                out.push_str(text);
            }
        }
        out
    }

    pub fn tools(&self) -> Vec<&ToolCall> {
        self.parts
            .iter()
            .filter_map(|part| match part {
                Part::Tool(call) => Some(call),
                _ => None,
            })
            .collect()
    }

    pub fn subagents(&self) -> Vec<&SubagentPart> {
        self.parts
            .iter()
            .filter_map(|part| match part {
                Part::Subagent(subagent) => Some(subagent),
                _ => None,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    pub provider: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPicker {
    pub filter: String,
    pub selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandPalette {
    pub query: String,
    pub selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryOverlay {
    pub selected: usize,
    pub adding: Option<String>,
    pub add_scope: tipple_config::MemoryScope,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionEntry {
    pub tool: String,
    pub pattern: String,
    pub decision: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionsOverlay {
    pub selected: usize,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeEditorInput {
    Name(String),
    Hex(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemePicker {
    pub names: Vec<&'static str>,
    pub selected: usize,
    pub original: Theme,
    pub original_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeEditor {
    pub name: String,
    pub original_name: String,
    pub original: Theme,
    pub draft: Theme,
    pub selected: usize,
    pub input: Option<ThemeEditorInput>,
    pub message: Option<String>,
    pub dir: std::path::PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageOverlay {
    pub path: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePlacement {
    pub path: String,
    pub x: u16,
    pub y: u16,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideTab {
    Files,
    Diff,
    Todo,
    Usage,
    Git,
    Sessions,
    Jobs,
    Map,
}

impl SideTab {
    pub fn from_index(index: usize) -> Self {
        match index % 8 {
            0 => SideTab::Files,
            1 => SideTab::Diff,
            2 => SideTab::Todo,
            3 => SideTab::Usage,
            4 => SideTab::Git,
            5 => SideTab::Sessions,
            6 => SideTab::Jobs,
            _ => SideTab::Map,
        }
    }

    pub fn index(&self) -> usize {
        match self {
            SideTab::Files => 0,
            SideTab::Diff => 1,
            SideTab::Todo => 2,
            SideTab::Usage => 3,
            SideTab::Git => 4,
            SideTab::Sessions => 5,
            SideTab::Jobs => 6,
            SideTab::Map => 7,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            SideTab::Files => "Files",
            SideTab::Diff => "Diff",
            SideTab::Todo => "Todo",
            SideTab::Usage => "Usage",
            SideTab::Git => "Git",
            SideTab::Sessions => "Sessions",
            SideTab::Jobs => "Jobs",
            SideTab::Map => "Map",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapFileView {
    pub path: String,
    pub language: String,
    pub rank_micros: u64,
    pub symbols: Vec<String>,
    pub deps: Vec<String>,
    pub dependents: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapView {
    pub files: Vec<MapFileView>,
    pub total_files: usize,
    pub total_symbols: usize,
    pub edges: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobView {
    pub id: String,
    pub command: String,
    pub status: String,
    pub pid: u32,
    pub elapsed_ms: u64,
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobOutput {
    pub id: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub status: Option<char>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: char,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    pub text: String,
    pub done: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitKind {
    Tool,
    Subagent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub message: usize,
    pub part: usize,
    pub kind: HitKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneRects {
    pub tab_bar: Rect,
    pub transcript: Rect,
    pub composer: Rect,
    pub status_bar: Rect,
    pub sidebar: Option<Rect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragState {
    pub start_x: u16,
    pub start_width: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Streaming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Composer,
    Transcript,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FindState {
    pub query: String,
    pub index: usize,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisualState {
    pub anchor: usize,
    pub cursor: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyBlock {
    pub label: String,
    pub text: String,
    pub message_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LongSessionView {
    pub status: String,
    pub tick: usize,
    pub remaining_secs: u64,
    pub min_remaining_secs: u64,
    pub cost_micros: u64,
    pub report_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalPrompt {
    pub request_id: u64,
    pub tool: String,
    pub input: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewPrompt {
    pub request_id: u64,
    pub change: tipple_tools::PendingChange,
    pub selected: usize,
    pub choices: Vec<Option<tipple_tools::HunkChoice>>,
    pub editing: Option<String>,
}

impl ReviewPrompt {
    pub fn new(request_id: u64, change: tipple_tools::PendingChange) -> Self {
        let choices = vec![None; change.hunks.len()];
        Self {
            request_id,
            change,
            selected: 0,
            choices,
            editing: None,
        }
    }

    pub fn response(&self, accepted: bool) -> tipple_tools::ReviewResponse {
        let choices = self
            .choices
            .iter()
            .map(|choice| choice.clone().unwrap_or(tipple_tools::HunkChoice::Reject))
            .collect();
        tipple_tools::ReviewResponse { accepted, choices }
    }
}

pub fn format_second_opinion_report(report: &tipple_loop::SecondOpinionReport) -> String {
    let mut text = format!(
        "second opinion ({}/{}): {}",
        report.provider, report.model, report.summary
    );
    for finding in &report.findings {
        let location = match (&finding.file, finding.line) {
            (Some(file), Some(line)) => format!("{file}:{line}"),
            (Some(file), None) => file.clone(),
            _ => "change".to_string(),
        };
        text.push_str(&format!(
            "\n  [{}] {}: {}",
            finding.severity, location, finding.reason
        ));
    }
    if report.blocking {
        text.push_str("\nblocking findings need resolution or an explicit override");
    }
    text
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecondOpinionPrompt {
    pub request_id: u64,
    pub report: tipple_loop::SecondOpinionReport,
    pub editing: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    pub id: String,
    pub title: Option<String>,
    pub model: String,
    pub messages: usize,
    pub updated_at: u64,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub folder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredMessage {
    pub role: Role,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPicker {
    pub selected: usize,
    pub confirm_delete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingStep {
    Provider,
    ApiKey,
    Model,
    Channel,
}

pub const UPDATE_CHANNELS: [&str; 3] = ["stable", "beta", "nightly"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Onboarding {
    pub step: OnboardingStep,
    pub providers: Vec<String>,
    pub provider_index: usize,
    pub api_key: String,
    pub models: Vec<ModelOption>,
    pub model_index: usize,
    pub channel_index: usize,
}

pub const MAX_MENTION_MATCHES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointEntry {
    pub id: u64,
    pub tool: String,
    pub path: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSearchEntry {
    pub session_id: String,
    pub title: Option<String>,
    pub snippet: String,
    pub last_used: u64,
    pub message_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillPicker {
    pub query: String,
    pub selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointsOverlay {
    pub entries: Vec<CheckpointEntry>,
    pub selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindTarget {
    pub index: usize,
    pub preview: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindPicker {
    pub targets: Vec<RewindTarget>,
    pub selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTab {
    pub id: u64,
    pub session_id: String,
    pub title: Option<String>,
    pub messages: Vec<Message>,
    pub input: String,
    pub cursor: usize,
    pub scroll_from_bottom: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micros: u64,
    pub context_tokens: u64,
    pub context_window: u64,
    pub had_user_message: bool,
    pub todos: Vec<TodoItem>,
    pub streaming: bool,
    pub approval: Option<ApprovalPrompt>,
    pub approval_queue: Vec<ApprovalPrompt>,
    pub review: Option<ReviewPrompt>,
    pub bookmarks: Vec<usize>,
    pub bookmark_cursor: usize,
    pub second_opinion: Option<SecondOpinionPrompt>,
    pub touched_files: Vec<String>,
    pub touched_selected: usize,
    pub safeguard_banner: Option<String>,
    pub error_card: Option<FriendlyError>,
}

fn tab_label_text(text: &str, max: usize) -> String {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() <= max {
        return clean;
    }
    let mut out: String = clean.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

impl SessionTab {
    pub fn empty(id: u64) -> Self {
        Self {
            id,
            session_id: String::new(),
            title: None,
            messages: Vec::new(),
            input: String::new(),
            cursor: 0,
            scroll_from_bottom: 0,
            input_tokens: 0,
            output_tokens: 0,
            cost_micros: 0,
            context_tokens: 0,
            context_window: 0,
            had_user_message: false,
            todos: Vec::new(),
            streaming: false,
            approval: None,
            approval_queue: Vec::new(),
            review: None,
            bookmarks: Vec::new(),
            bookmark_cursor: 0,
            second_opinion: None,
            touched_files: Vec::new(),
            touched_selected: 0,
            safeguard_banner: None,
            error_card: None,
        }
    }

    fn current_message(&mut self) -> &mut Message {
        let needs_new = match self.messages.last() {
            Some(message) => message.role != Role::Assistant,
            None => true,
        };
        if needs_new {
            self.messages.push(Message {
                role: Role::Assistant,
                parts: Vec::new(),
                streaming: true,
                timestamp: now_millis(),
            });
        }
        let index = self.messages.len().saturating_sub(1);
        &mut self.messages[index]
    }

    pub fn apply_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::MessageStarted(role) => {
                self.streaming = true;
                self.messages.push(Message {
                    role,
                    parts: Vec::new(),
                    streaming: role == Role::Assistant || role == Role::Tool,
                    timestamp: now_millis(),
                });
            }
            AppEvent::Delta(text) => {
                self.streaming = true;
                let message = self.current_message();
                match message.parts.last_mut() {
                    Some(Part::Text(existing)) => existing.push_str(&text),
                    _ => message.parts.push(Part::Text(text)),
                }
            }
            AppEvent::ReasoningDelta(text) => {
                self.streaming = true;
                let message = self.current_message();
                match message.parts.last_mut() {
                    Some(Part::Reasoning(existing)) => existing.push_str(&text),
                    _ => message.parts.push(Part::Reasoning(text)),
                }
            }
            AppEvent::StreamReset { text, thinking } => {
                if let Some(message) = self.messages.last_mut() {
                    if message.role == Role::Assistant && message.streaming {
                        message
                            .parts
                            .retain(|part| !matches!(part, Part::Text(_) | Part::Reasoning(_)));
                        if !thinking.is_empty() {
                            message.parts.push(Part::Reasoning(thinking));
                        }
                        if !text.is_empty() {
                            message.parts.push(Part::Text(text));
                        }
                    }
                }
            }
            AppEvent::ToolCallStarted { name, summary } => {
                let message = self.current_message();
                message.parts.push(Part::Tool(ToolCall {
                    name,
                    summary,
                    status: ToolStatus::Running,
                    output: String::new(),
                    expanded: false,
                    started_ms: 0,
                    checkpoint_id: None,
                }));
            }
            AppEvent::ToolCallProgress(text) => {
                for message in self.messages.iter_mut().rev() {
                    for part in message.parts.iter_mut().rev() {
                        if let Part::Tool(call) = part {
                            call.output.push_str(&text);
                            return;
                        }
                    }
                }
            }
            AppEvent::ToolCallCompleted { ok } => {
                let mut remaining = true;
                for message in self.messages.iter_mut().rev() {
                    for part in message.parts.iter_mut().rev() {
                        if let Part::Tool(call) = part {
                            if matches!(call.status, ToolStatus::Running | ToolStatus::Pending) {
                                call.status = if ok {
                                    ToolStatus::Done
                                } else {
                                    ToolStatus::Failed
                                };
                                remaining = false;
                                break;
                            }
                        }
                    }
                    if !remaining {
                        break;
                    }
                }
            }
            AppEvent::MessageCompleted => {
                self.streaming = false;
                if let Some(message) = self.messages.last_mut() {
                    message.streaming = false;
                }
            }
            AppEvent::TurnError(text) => {
                self.streaming = false;
                self.messages.push(Message::new(Role::System, text));
            }
            AppEvent::Info(text) => {
                self.messages.push(Message::new(Role::System, text));
            }
            AppEvent::Usage {
                input_tokens,
                output_tokens,
                cost_micros,
            } => {
                self.input_tokens = input_tokens;
                self.output_tokens = output_tokens;
                self.cost_micros = cost_micros;
            }
            AppEvent::ContextUsage {
                used_tokens,
                window_tokens,
            } => {
                self.context_tokens = used_tokens;
                self.context_window = window_tokens;
            }
            AppEvent::TodoUpdated(items) => {
                self.todos = items;
            }
            AppEvent::SessionTitleChanged { id, title } => {
                if self.session_id == id {
                    self.title = Some(title);
                }
            }
            AppEvent::PermissionRequested {
                request_id,
                tool,
                input,
            } => {
                self.streaming = true;
                let prompt = ApprovalPrompt {
                    request_id,
                    tool,
                    input,
                };
                if self.approval.is_none() {
                    self.approval = Some(prompt);
                } else {
                    self.approval_queue.push(prompt);
                }
            }
            AppEvent::ReviewRequested { request_id, change } => {
                self.streaming = true;
                self.review = Some(ReviewPrompt::new(request_id, change));
            }
            AppEvent::SecondOpinionRequested { request_id, report } => {
                self.streaming = true;
                self.second_opinion = Some(SecondOpinionPrompt {
                    request_id,
                    report,
                    editing: false,
                    reason: String::new(),
                });
            }
            _ => {}
        }
    }

    pub fn label(&self) -> String {
        if let Some(title) = self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            return tab_label_text(title, 36);
        }
        if let Some(prompt) = self
            .messages
            .iter()
            .find(|message| message.role == Role::User)
            .map(|message| message.text())
        {
            let line = prompt
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("")
                .trim();
            if !line.is_empty() {
                return tab_label_text(line, 36);
            }
        }
        if !self.input.trim().is_empty() {
            return tab_label_text(self.input.trim(), 36);
        }
        if self.session_id.is_empty() {
            "New session".to_string()
        } else {
            "Untitled session".to_string()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchFocus {
    Query,
    Glob,
    Case,
    Mode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSearch {
    pub query: String,
    pub include_glob: String,
    pub case_sensitive: bool,
    pub semantic: bool,
    pub focus: SearchFocus,
    pub matches: Vec<SearchMatch>,
    pub groups: Vec<SearchGroup>,
    pub truncated: bool,
    pub error: Option<String>,
    pub selected: usize,
    pub loading: bool,
    pub dirty: bool,
    pub due_ms: u64,
    pub seq: u64,
    pub accepted_seq: u64,
}

impl WorkspaceSearch {
    pub fn new(query: String, now_ms: u64) -> Self {
        Self {
            query,
            include_glob: String::new(),
            case_sensitive: false,
            semantic: false,
            focus: SearchFocus::Query,
            matches: Vec::new(),
            groups: Vec::new(),
            truncated: false,
            error: None,
            selected: 0,
            loading: false,
            dirty: true,
            due_ms: now_ms + SEARCH_DEBOUNCE_MS,
            seq: 0,
            accepted_seq: 0,
        }
    }

    pub fn mark_dirty(&mut self, now_ms: u64) {
        self.dirty = true;
        self.due_ms = now_ms + SEARCH_DEBOUNCE_MS;
    }

    pub fn apply_output(&mut self, seq: u64, output: SearchOutput) {
        if seq < self.accepted_seq {
            return;
        }
        self.accepted_seq = seq;
        self.matches = output.matches;
        self.groups = group_matches(&self.matches);
        self.truncated = output.truncated;
        self.error = output.error;
        self.loading = false;
        if self.selected >= self.matches.len() {
            self.selected = self.matches.len().saturating_sub(1);
        }
    }

    pub fn selected_match(&self) -> Option<&SearchMatch> {
        self.matches.get(self.selected)
    }
}

pub const SEARCH_DEBOUNCE_MS: u64 = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRequest {
    pub seq: u64,
    pub cwd: String,
    pub query: String,
    pub include_glob: String,
    pub case_sensitive: bool,
    pub semantic: bool,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindConfirm {
    pub keep: usize,
    pub keep_user_messages: usize,
    pub text: String,
    pub checkpoints: usize,
    pub revert_checkpoint: u64,
}

pub fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn short_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = trimmed.split('/').filter(|part| !part.is_empty()).collect();
    let home = std::env::var("HOME").unwrap_or_default();
    let home = home.trim_end_matches('/');
    if !home.is_empty() && trimmed.starts_with(home) {
        let rest = trimmed[home.len()..].trim_start_matches('/');
        if rest.is_empty() {
            return "~".to_string();
        }
        let rest_parts: Vec<&str> = rest.split('/').collect();
        let tail = if rest_parts.len() > 2 {
            rest_parts[rest_parts.len() - 2..].join("/")
        } else {
            rest_parts.join("/")
        };
        return format!("~/{tail}");
    }
    if parts.len() > 2 {
        parts[parts.len() - 2..].join("/")
    } else {
        trimmed.to_string()
    }
}

pub fn is_builtin_command(name: &str) -> bool {
    COMMANDS.iter().any(|(builtin, _)| *builtin == name)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionState {
    pub query: String,
    pub selected: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    AllowOnce,
    AlwaysAllow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    MessageStarted(Role),
    Delta(String),
    ReasoningDelta(String),
    StreamReset {
        text: String,
        thinking: String,
    },
    ToolCallStarted {
        name: String,
        summary: String,
    },
    ToolCallProgress(String),
    ToolCallCompleted {
        ok: bool,
    },
    MessageCompleted,
    Usage {
        input_tokens: u64,
        output_tokens: u64,
        cost_micros: u64,
    },
    ContextUsage {
        used_tokens: u64,
        window_tokens: u64,
    },
    Info(String),
    PermissionRequested {
        request_id: u64,
        tool: String,
        input: String,
    },
    ReviewRequested {
        request_id: u64,
        change: tipple_tools::PendingChange,
    },
    SecondOpinionStarted {
        provider: String,
        model: String,
    },
    SecondOpinionReport(tipple_loop::SecondOpinionReport),
    SecondOpinionWarning(String),
    SecondOpinionRequested {
        request_id: u64,
        report: tipple_loop::SecondOpinionReport,
    },
    LongSessionUpdate {
        status: String,
        tick: usize,
        remaining_secs: u64,
        min_remaining_secs: u64,
        cost_micros: u64,
        report_path: Option<String>,
    },
    SessionChanged {
        id: String,
    },
    SessionsLoaded(Vec<SessionEntry>),
    SessionRestored {
        id: String,
        messages: Vec<RestoredMessage>,
        tokens: u64,
        cost_micros: u64,
    },
    RuntimeReady {
        provider: String,
        model: String,
        models: Vec<ModelOption>,
    },
    TurnError(String),
    Compacted {
        saved_tokens: u32,
    },
    SubagentEvent {
        subagent_id: String,
        text: String,
    },
    TodoUpdated(Vec<TodoItem>),
    FilesUpdated(Vec<FileEntry>),
    DiffUpdated(Vec<DiffLine>),
    OnboardingRequired {
        providers: Vec<String>,
    },
    WorkspaceFiles(Vec<String>),
    TemplatesLoaded(Vec<(String, String)>),
    SessionTitleChanged {
        id: String,
        title: String,
    },
    ModelFallback {
        from: String,
        to: String,
        reason: String,
    },
    HookDenied {
        tool: String,
        reason: String,
    },
    HooksLoaded(usize),
    AgentsLoaded(Vec<(String, String)>),
    AgentChanged(String),
    PermissionMode(String),
    GitContext {
        cwd: String,
        branch: Option<String>,
        dirty: usize,
    },
    GitDetails {
        entries: Vec<tipple_tools::GitStatusEntry>,
        staged_diff: Vec<DiffLine>,
    },
    GitPanel {
        branches: Vec<tipple_tools::git_ops::GitBranchInfo>,
        stashes: Vec<tipple_tools::git_ops::GitStashEntry>,
        conflicts: Vec<String>,
        operation: Option<String>,
    },
    ToolCheckpoint(u64),
    CheckpointsUpdated(usize),
    CheckpointsList(Vec<CheckpointEntry>),
    CheckpointsReverted {
        count: usize,
        paths: Vec<String>,
    },
    SearchResults {
        seq: u64,
        output: SearchOutput,
    },
    SkillsLoaded(Vec<(String, String)>),
    SessionSearchResults(Vec<SessionSearchEntry>),
    JumpToTurn(usize),
    SessionBookmarks(Vec<usize>),
    PrCreated {
        url: Option<String>,
        branch: String,
        summary: String,
    },
    PrReviewed {
        number: u64,
        summary: String,
    },
    CiWatchStatus(Option<String>),
    CiWatchFinished(String),
    IssueLoaded {
        text: String,
    },
    CommitFinished(String),
    UpdateAvailable(String),
    BudgetWarning {
        scope: String,
        spent_micros: u64,
        cap_micros: u64,
    },
    BudgetExceeded {
        scope: String,
        spent_micros: u64,
        cap_micros: u64,
    },
    BudgetAsk {
        scope: String,
        spent_micros: u64,
        cap_micros: u64,
        threshold_micros: u64,
    },
    UsageLedger(crate::usage::UsageView),
    PermissionsLoaded(Vec<PermissionEntry>),
    McpStatus(usize),
    JobsUpdated {
        jobs: Vec<JobView>,
        output: Option<JobOutput>,
    },
    MapUpdated(MapView),
    SafeguardBlocked {
        rule: String,
        category: String,
        message: String,
        decision: String,
        tool: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Tick(u64),
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Resize(u16, u16),
    Focus(bool),
    App(AppEvent),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Quit,
    Submit(String),
    SubmitTemplate(String),
    RenameSession {
        id: String,
        title: String,
    },
    SetAgent(String),
    Compact,
    CompactPreview,
    CompactWithSummary(String),
    RefreshWorkspace,
    GitCommand(String),
    GitWorkflowCommand(String),
    UndoLast,
    ListCheckpoints,
    RevertToCheckpoint(u64),
    Rewind {
        keep_user_messages: usize,
        revert_checkpoint: Option<u64>,
    },
    OpenFile {
        path: String,
        line: Option<usize>,
    },
    RunSkill(String),
    SearchSessions(String),
    ExportSession(String),
    ImportSession(String),
    Interrupt,
    Approve {
        request_id: u64,
        decision: ApprovalDecision,
    },
    ResolveReview {
        request_id: u64,
        response: tipple_tools::ReviewResponse,
    },
    ResolveSecondOpinion {
        request_id: u64,
        override_reason: Option<String>,
    },
    SwitchModel {
        provider: String,
        model: String,
    },
    NewSession,
    ForkSession(Option<String>),
    ForkSessionAt {
        user_messages: usize,
        from_user: bool,
        label: Option<String>,
    },
    ResumeSession(String),
    ResumeSessionAt {
        id: String,
        message_index: usize,
    },
    CreatePr {
        title: Option<String>,
    },
    ReviewPr {
        number: u64,
        apply: bool,
    },
    WatchCi {
        number: u64,
        once: bool,
        fix: bool,
    },
    IssueCommand(String),
    CommitCommand(String),
    AuditCommand(String),
    RefreshSessions,
    DeleteSession(String),
    SetSessionPinned {
        id: String,
        pinned: bool,
    },
    SetSessionTags {
        id: String,
        tags: Vec<String>,
    },
    SetSessionFolder {
        id: String,
        folder: Option<String>,
    },
    AddBookmark {
        message_index: usize,
        label: String,
    },
    RemoveBookmark {
        message_index: usize,
    },
    SaveProvider {
        provider: String,
        api_key: String,
        model: String,
    },
    SaveTheme {
        theme: String,
    },
    SaveChannel {
        channel: String,
    },
    RefreshUsage,
    RefreshJobs,
    RefreshMap,
    ChangeWorkspace(String),
    RefreshPermissions,
    TogglePermission(PermissionEntry),
    RemoveSessionGrant(PermissionEntry),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageCacheKey {
    pub width: u16,
    pub wrap: bool,
    pub theme: Theme,
    pub reasoning_expanded: bool,
    pub tools_expanded: bool,
    pub subagents_expanded: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CachedMessage {
    pub fingerprint: u64,
    pub lines: Vec<Line>,
    pub hits: Vec<(usize, Hit)>,
}

pub struct TuiState {
    pub messages: Vec<Message>,
    pub input: String,
    pub cursor: usize,
    pub history: Vec<String>,
    pub history_pos: Option<usize>,
    pub history_draft: Option<String>,
    pub focus: Focus,
    pub sidebar_open: bool,
    pub sidebar_width: u16,
    pub sidebar_scroll: usize,
    pub tab: SideTab,
    pub files: Vec<FileEntry>,
    pub diff: Vec<DiffLine>,
    pub todos: Vec<TodoItem>,
    pub jobs: Vec<JobView>,
    pub jobs_output: Option<JobOutput>,
    pub jobs_running_seen: std::collections::BTreeSet<String>,
    pub jobs_notified: std::collections::BTreeSet<String>,
    pub map: Option<MapView>,
    pub safeguard_banner: Option<String>,
    pub scroll_from_bottom: usize,
    pub status: Status,
    pub provider: String,
    pub model: String,
    pub models: Vec<ModelOption>,
    pub model_picker: Option<ModelPicker>,
    pub onboarding: Option<Onboarding>,
    pub settings_open: bool,
    pub settings_selected: usize,
    pub find: Option<FindState>,
    pub find_matches: Vec<usize>,
    pub visual: Option<VisualState>,
    pub clipboard: Option<String>,
    pub theme: Theme,
    pub theme_name: String,
    pub approval: Option<ApprovalPrompt>,
    pub approval_queue: Vec<ApprovalPrompt>,
    pub review: Option<ReviewPrompt>,
    pub second_opinion: Option<SecondOpinionPrompt>,
    pub diff_review: Option<crate::diff_review::DiffReview>,
    pub long_session: Option<LongSessionView>,
    pub mcp_configured: usize,
    pub session_id: String,
    pub session_picker: Option<SessionPicker>,
    pub sessions: Vec<SessionEntry>,
    pub ctrl_c_pending: bool,
    pub palette_selected: usize,
    pub command_palette: Option<CommandPalette>,
    pub palette_recent: Vec<String>,
    pub leader_pending: bool,
    pub help_open: bool,
    pub reasoning_expanded: bool,
    pub tools_expanded: bool,
    pub subagents_expanded: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micros: u64,
    pub context_tokens: u64,
    pub context_window: u64,
    pub elapsed_ms: u64,
    pub completion_started_ms: Option<u64>,
    pub quit: bool,
    pub had_user_message: bool,
    pub info: Option<String>,
    pub toast_started_ms: u64,
    pub mouse_enabled: bool,
    pub reduced_motion: bool,
    pub prefs_dirty: bool,
    pub pane_rects: Option<PaneRects>,
    pub terminal_size: (u16, u16),
    pub hits: Vec<Hit>,
    pub drag: Option<DragState>,
    pub overlay_since: Option<u64>,
    pub workspace_files: Vec<String>,
    pub mention: Option<MentionState>,
    pub templates: Vec<(String, String)>,
    pub pasted_note: Option<String>,
    pub wrap: bool,
    pub hooks_count: usize,
    pub session_rename: Option<String>,
    pub session_tagging: Option<String>,
    pub session_folder_edit: Option<String>,
    pub agent: String,
    pub agents: Vec<(String, String)>,
    pub permission_mode: String,
    pub cwd: String,
    pub git_branch: Option<String>,
    pub git_dirty: usize,
    pub git_entries: Vec<tipple_tools::GitStatusEntry>,
    pub git_branches: Vec<tipple_tools::git_ops::GitBranchInfo>,
    pub git_stashes: Vec<tipple_tools::git_ops::GitStashEntry>,
    pub git_conflicts: Vec<String>,
    pub git_operation: Option<String>,
    pub staged_diff: Vec<DiffLine>,
    pub message_cache_key: Option<MessageCacheKey>,
    pub message_cache: Vec<CachedMessage>,
    pub checkpoints: usize,
    pub checkpoints_overlay: Option<CheckpointsOverlay>,
    pub rewind_picker: Option<RewindPicker>,
    pub rewind_confirm: Option<RewindConfirm>,
    pub edit_rewind: Option<usize>,
    pub error_card: Option<FriendlyError>,
    pub keymap: Keymap,
    pub session_tabs: Vec<SessionTab>,
    pub active_tab: usize,
    pub session_drafts: std::collections::HashMap<String, (String, usize)>,
    pub next_tab_id: u64,
    pub tab_close_confirm: bool,
    pub workspace_search: Option<WorkspaceSearch>,
    pub file_links: Vec<FileRef>,
    pub selected_file: usize,
    pub touched_files: Vec<String>,
    pub touched_selected: usize,
    pub notify: bool,
    pub notify_sound: bool,
    pub notify_command: String,
    pub focused: bool,
    pub turn_started_ms: u64,
    pub pending_completion: Option<String>,
    pub skills: Vec<(String, String)>,
    pub skill_picker: Option<SkillPicker>,
    pub session_search: String,
    pub session_search_results: Vec<SessionSearchEntry>,
    pub jump_target: Option<usize>,
    pub bookmarks: Vec<usize>,
    pub bookmark_cursor: usize,
    pub last_pr: Option<String>,
    pub ci_watch: Option<String>,
    pub session_import: Option<String>,
    pub update_notice: Option<String>,
    pub budget_warning: bool,
    pub budget_exceeded: bool,
    pub usage: Option<crate::usage::UsageView>,
    pub workspace_picker: Option<crate::workspaces::WorkspacePicker>,
    pub workspace_recents: Vec<String>,
    pub last_diagnostics: Option<crate::diagnostics::DiagnosticsSummary>,
    pub memory_overlay: Option<MemoryOverlay>,
    pub memory_entries: Vec<tipple_config::MemoryEntry>,
    pub permissions_overlay: Option<PermissionsOverlay>,
    pub permissions: Vec<PermissionEntry>,
    pub theme_editor: Option<ThemeEditor>,
    pub theme_picker: Option<ThemePicker>,
    pub image_protocol: crate::canvas::ImageProtocol,
    pub image_overlay: Option<ImageOverlay>,
    pub image_placement: Option<ImagePlacement>,
    pub language: Language,
    pub screen_reader: bool,
    pub no_color: bool,
}

impl Default for TuiState {
    fn default() -> Self {
        Self::new()
    }
}

pub fn palette_theme_items(names: &[&str], active: &str) -> Vec<crate::palette::PaletteItem> {
    names
        .iter()
        .map(|theme| {
            let is_active = theme.eq_ignore_ascii_case(active);
            let title = if is_active {
                format!("Theme: {theme} (active)")
            } else {
                format!("Theme: {theme}")
            };
            let id = format!("theme:{theme}");
            crate::palette::PaletteItem::new(
                &id,
                &title,
                "Switch colour theme",
                "/theme",
                &["theme", "colour", "color", theme],
            )
        })
        .collect()
}

impl TuiState {
    pub fn new() -> Self {
        let mut state = Self {
            messages: Vec::new(),
            input: String::new(),
            cursor: 0,
            history: Vec::new(),
            history_pos: None,
            history_draft: None,
            focus: Focus::Composer,
            sidebar_open: false,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            sidebar_scroll: 0,
            tab: SideTab::Files,
            files: Vec::new(),
            diff: Vec::new(),
            todos: Vec::new(),
            jobs: Vec::new(),
            jobs_running_seen: std::collections::BTreeSet::new(),
            jobs_notified: std::collections::BTreeSet::new(),
            jobs_output: None,
            map: None,
            safeguard_banner: None,
            scroll_from_bottom: 0,
            status: Status::Idle,
            provider: "anthropic".to_string(),
            model: "claude-sonnet".to_string(),
            models: default_models(),
            model_picker: None,
            onboarding: None,
            settings_open: false,
            settings_selected: 0,
            find: None,
            find_matches: Vec::new(),
            visual: None,
            clipboard: None,
            theme: theme_by_name(DEFAULT_THEME),
            theme_name: DEFAULT_THEME.to_string(),
            approval: None,
            approval_queue: Vec::new(),
            review: None,
            second_opinion: None,
            diff_review: None,
            long_session: None,
            mcp_configured: 0,
            session_id: String::new(),
            session_picker: None,
            sessions: Vec::new(),
            ctrl_c_pending: false,
            palette_selected: 0,
            command_palette: None,
            palette_recent: Vec::new(),
            leader_pending: false,
            help_open: false,
            reasoning_expanded: false,
            tools_expanded: false,
            subagents_expanded: false,
            input_tokens: 0,
            output_tokens: 0,
            cost_micros: 0,
            context_tokens: 0,
            context_window: 0,
            elapsed_ms: 0,
            completion_started_ms: None,
            quit: false,
            had_user_message: false,
            info: None,
            toast_started_ms: 0,
            mouse_enabled: true,
            reduced_motion: false,
            prefs_dirty: false,
            pane_rects: None,
            terminal_size: (0, 0),
            hits: Vec::new(),
            drag: None,
            overlay_since: None,
            workspace_files: Vec::new(),
            mention: None,
            templates: Vec::new(),
            pasted_note: None,
            wrap: true,
            hooks_count: 0,
            session_rename: None,
            session_tagging: None,
            session_folder_edit: None,
            agent: "general".to_string(),
            agents: BUILTIN_AGENTS
                .iter()
                .map(|(name, description)| ((*name).to_string(), (*description).to_string()))
                .collect(),
            permission_mode: "auto".to_string(),
            cwd: String::new(),
            git_branch: None,
            git_dirty: 0,
            git_entries: Vec::new(),
            git_branches: Vec::new(),
            git_stashes: Vec::new(),
            git_conflicts: Vec::new(),
            git_operation: None,
            staged_diff: Vec::new(),
            message_cache_key: None,
            message_cache: Vec::new(),
            checkpoints: 0,
            checkpoints_overlay: None,
            rewind_picker: None,
            rewind_confirm: None,
            edit_rewind: None,
            error_card: None,
            keymap: Keymap::default(),
            session_tabs: vec![SessionTab::empty(1)],
            active_tab: 0,
            session_drafts: std::collections::HashMap::new(),
            next_tab_id: 2,
            tab_close_confirm: false,
            workspace_search: None,
            file_links: Vec::new(),
            selected_file: 0,
            touched_files: Vec::new(),
            touched_selected: 0,
            notify: true,
            notify_sound: true,
            notify_command: String::new(),
            focused: true,
            turn_started_ms: 0,
            pending_completion: None,
            skills: Vec::new(),
            skill_picker: None,
            session_search: String::new(),
            session_search_results: Vec::new(),
            jump_target: None,
            bookmarks: Vec::new(),
            bookmark_cursor: 0,
            last_pr: None,
            ci_watch: None,
            session_import: None,
            update_notice: None,
            budget_warning: false,
            budget_exceeded: false,
            usage: None,
            workspace_picker: None,
            workspace_recents: Vec::new(),
            last_diagnostics: None,
            memory_overlay: None,
            memory_entries: Vec::new(),
            permissions_overlay: None,
            permissions: Vec::new(),
            theme_editor: None,
            theme_picker: None,
            image_protocol: crate::canvas::ImageProtocol::detect(),
            image_overlay: None,
            image_placement: None,
            language: Language::detect(),
            screen_reader: screen_reader_from_env(),
            no_color: no_color_from_env(),
        };
        state.apply_accessibility_defaults();
        state
    }

    fn apply_accessibility_defaults(&mut self) {
        if self.no_color {
            self.theme = crate::theme::monochrome(self.theme);
        }
        if self.screen_reader {
            self.reduced_motion = true;
            let theme = crate::theme::theme_by_name("high-contrast");
            self.theme = if self.no_color {
                crate::theme::monochrome(theme)
            } else {
                theme
            };
            self.theme_name = self.theme.name.to_string();
        }
    }

    pub fn tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }

    pub fn is_streaming(&self) -> bool {
        self.status == Status::Streaming
    }

    pub fn is_splash(&self) -> bool {
        !self.had_user_message
    }

    pub fn is_animating(&self) -> bool {
        !self.reduced_motion
            && (self.is_streaming()
                || self.splash_animating()
                || self.completion_active()
                || self.overlay_animating())
    }

    pub fn splash_progress(&self) -> f32 {
        if self.reduced_motion {
            return 1.0;
        }
        (self.elapsed_ms as f32 / SPLASH_ANIM_MS as f32).clamp(0.0, 1.0)
    }

    pub fn splash_animating(&self) -> bool {
        self.is_splash() && self.splash_progress() < 1.0
    }

    pub fn completion_progress(&self) -> f32 {
        match self.completion_started_ms {
            Some(started) if !self.reduced_motion => {
                (self.elapsed_ms.saturating_sub(started) as f32 / COMPLETION_FLOURISH_MS as f32)
                    .clamp(0.0, 1.0)
            }
            _ => 1.0,
        }
    }

    pub fn completion_active(&self) -> bool {
        self.completion_started_ms.is_some()
            && !self.reduced_motion
            && self.completion_progress() < 1.0
    }

    pub fn pulse_phase(&self) -> f32 {
        if self.reduced_motion {
            return 0.5;
        }
        let phase = (self.elapsed_ms % PULSE_PERIOD_MS) as f32 / PULSE_PERIOD_MS as f32;
        if phase < 0.5 {
            phase * 2.0
        } else {
            (1.0 - phase) * 2.0
        }
    }

    pub fn overlay_animating(&self) -> bool {
        match self.overlay_since {
            Some(started) => self.elapsed_ms.saturating_sub(started) < OVERLAY_ANIM_MS,
            None => false,
        }
    }

    pub fn overlay_progress(&self) -> f32 {
        if self.reduced_motion {
            return 1.0;
        }
        match self.overlay_since {
            Some(started) => {
                let elapsed = self.elapsed_ms.saturating_sub(started);
                (elapsed as f32 / OVERLAY_ANIM_MS as f32).clamp(0.0, 1.0)
            }
            None => 1.0,
        }
    }

    pub fn frame_timeout_ms(&self) -> u64 {
        if self.is_animating() {
            ACTIVE_FRAME_MS
        } else {
            IDLE_FRAME_MS
        }
    }

    pub fn spinner_frame(&self) -> &'static str {
        if self.reduced_motion {
            return SPINNER_FRAMES[0];
        }
        let index = (self.elapsed_ms / SPINNER_FRAME_MS) as usize % SPINNER_FRAMES.len();
        SPINNER_FRAMES[index]
    }

    pub fn cursor_visible(&self) -> bool {
        self.reduced_motion || (self.elapsed_ms / CURSOR_BLINK_MS) % 2 == 0 || self.is_streaming()
    }

    pub fn shimmer_phase(&self) -> f32 {
        if self.reduced_motion {
            return 0.25;
        }
        (self.elapsed_ms % SHIMMER_PERIOD_MS) as f32 / SHIMMER_PERIOD_MS as f32
    }

    pub fn last_message(&self) -> Option<&Message> {
        self.messages.last()
    }

    pub fn scroll_up(&mut self, lines: usize) {
        self.scroll_from_bottom = self.scroll_from_bottom.saturating_add(lines);
    }

    pub fn scroll_down(&mut self, lines: usize) {
        self.scroll_from_bottom = self.scroll_from_bottom.saturating_sub(lines);
    }

    pub fn follow_tail(&mut self) {
        self.scroll_from_bottom = 0;
    }

    pub fn follow_tail_active(&self) -> bool {
        self.scroll_from_bottom == 0
    }

    pub fn palette_active(&self) -> bool {
        self.input.starts_with('/') && !self.input.contains('\n')
    }

    pub fn palette_matches(&self) -> Vec<(String, String)> {
        let query = self.input.trim_start_matches('/').to_ascii_lowercase();
        let query = query.split_whitespace().next().unwrap_or("");
        let mut matches: Vec<(String, String)> = COMMANDS
            .iter()
            .map(|(name, description)| ((*name).to_string(), (*description).to_string()))
            .chain(self.templates.iter().cloned())
            .filter(|(name, _)| {
                let bare = name.trim_start_matches('/');
                bare.starts_with(query)
            })
            .collect();
        matches.dedup_by(|left, right| left.0 == right.0);
        matches
    }

    pub fn mention_matches(&self) -> Vec<String> {
        let Some(mention) = &self.mention else {
            return Vec::new();
        };
        fuzzy_filter(&mention.query, &self.workspace_files, MAX_MENTION_MATCHES)
    }

    pub fn mention_index(&self) -> usize {
        let len = self.mention_matches().len();
        if len == 0 {
            0
        } else {
            self.mention
                .as_ref()
                .map(|mention| mention.selected.min(len - 1))
                .unwrap_or(0)
        }
    }

    fn refresh_mention(&mut self) {
        let active = if self.focus == Focus::Composer && self.model_picker.is_none() {
            active_mention_token(&self.input)
        } else {
            None
        };
        match active {
            Some((_, query)) => {
                let matches =
                    fuzzy_filter(&query, &self.workspace_files, MAX_MENTION_MATCHES).len();
                match self.mention.as_mut() {
                    Some(state) if state.query == query => {
                        state.selected = state.selected.min(matches.saturating_sub(1));
                    }
                    _ => {
                        self.mention = Some(MentionState { query, selected: 0 });
                    }
                }
            }
            None => self.mention = None,
        }
    }

    fn accept_mention(&mut self) {
        let index = self.mention_index();
        let Some(path) = self.mention_matches().get(index).cloned() else {
            self.mention = None;
            return;
        };
        let Some((start, _)) = active_mention_token(&self.input) else {
            self.mention = None;
            return;
        };
        self.input = replace_mention_token(&self.input, start, &path);
        self.cursor = self.input.chars().count();
        self.mention = None;
    }

    pub fn palette_index(&self) -> usize {
        let len = self.palette_matches().len();
        if len == 0 {
            0
        } else {
            self.palette_selected.min(len - 1)
        }
    }

    pub fn command_palette_items(&self) -> Vec<crate::palette::PaletteItem> {
        use crate::palette::PaletteItem;
        let mut items: Vec<PaletteItem> = vec![
            PaletteItem::new(
                "session.new",
                "New session",
                "Start a fresh session",
                "/new",
                &["new", "session", "start"],
            ),
            PaletteItem::new(
                "session.switch",
                "Switch session",
                "Resume or pick another session",
                "/sessions",
                &["switch", "session", "resume", "pick"],
            ),
            PaletteItem::new(
                "session.search",
                "Search sessions",
                "Search saved sessions by text",
                "/sessions",
                &["search", "session", "find"],
            ),
            PaletteItem::new(
                "cmd:/export",
                "Export transcript",
                "Write the transcript as markdown",
                "/export",
                &["export", "save", "markdown", "session"],
            ),
            PaletteItem::new(
                "cmd:/cwd",
                "Switch workspace",
                "Open the workspace picker",
                "/cwd",
                &["workspace", "cwd", "directory", "project"],
            ),
            PaletteItem::new(
                "model.pick",
                "Switch model",
                "Pick a provider and model",
                "/model",
                &["model", "provider", "switch"],
            ),
            PaletteItem::new(
                "cmd:/memory",
                "Memory",
                "Show, add, or remove saved memory entries",
                "/memory",
                &["memory", "remember", "notes", "preferences"],
            ),
            PaletteItem::new(
                "cmd:/permissions",
                "Permissions",
                "Review and edit tool permission rules",
                "/permissions",
                &["permissions", "approval", "rules", "grants", "allow"],
            ),
            PaletteItem::new(
                "cmd:/usage",
                "Show usage",
                "Usage panel wired to the ledger",
                "/usage",
                &["usage", "cost", "spend", "tokens"],
            ),
            PaletteItem::new(
                "cmd:/compact",
                "Compact conversation",
                "Compact the conversation now, or preview what compaction will keep",
                "/compact",
                &["compact", "summarize", "context", "preview"],
            ),
            PaletteItem::new(
                "cmd:/undo",
                "Undo last checkpoint",
                "Revert the most recent file checkpoint",
                "/undo",
                &["undo", "revert", "checkpoint"],
            ),
            PaletteItem::new(
                "cmd:/checkpoints",
                "Browse checkpoints",
                "Browse and revert file checkpoints",
                "/checkpoints",
                &["checkpoints", "restore", "undo"],
            ),
            PaletteItem::new(
                "cmd:/edit",
                "Edit last message",
                "Edit and resend the last user message",
                "/edit",
                &["edit", "resend", "retry"],
            ),
            PaletteItem::new(
                "cmd:/rewind",
                "Rewind conversation",
                "Jump back to an earlier user message",
                "/rewind",
                &["rewind", "truncate", "back"],
            ),
            PaletteItem::new(
                "cmd:/open",
                "Open file",
                "Open a workspace file in your editor",
                "/open",
                &["open", "edit", "file", "editor"],
            ),
            PaletteItem::new(
                "cmd:/search",
                "Search workspace",
                "Search file contents across the workspace",
                "/search",
                &["search", "grep", "find", "content"],
            ),
            PaletteItem::new(
                "cmd:/diff",
                "Open diff panel",
                "Workspace changes in the side panel",
                "/diff",
                &["diff", "changes", "panel"],
            ),
            PaletteItem::new(
                "cmd:/diff-review",
                "Review applied edits",
                "Step through the hunks of tool edits and revert them one by one",
                "/diff-review",
                &["review", "diff", "hunks", "revert"],
            ),
            PaletteItem::new(
                "cmd:/git",
                "Git actions",
                "Stage, unstage, branch, commit, stash, fetch and pull",
                "/git",
                &["git", "stage", "branch", "commit", "stash", "pr"],
            ),
            PaletteItem::new(
                "cmd:/commit",
                "Scan and commit",
                "Scan staged changes for secrets and commit",
                "/commit",
                &["commit", "secret", "scan", "save"],
            ),
            PaletteItem::new(
                "cmd:/audit",
                "Dependency audit",
                "Audit dependencies for known vulnerabilities",
                "/audit",
                &[
                    "audit",
                    "security",
                    "vulnerabilities",
                    "cargo audit",
                    "npm audit",
                ],
            ),
            PaletteItem::new(
                "cmd:/pr",
                "Open pull request",
                "Commit, push, and open a pull request",
                "/pr",
                &["pr", "pull", "request", "push", "commit"],
            ),
            PaletteItem::new(
                "cmd:/find",
                "Find in transcript",
                "Search the transcript",
                "Ctrl+F",
                &["find", "search", "transcript"],
            ),
            PaletteItem::new(
                "cmd:/copy",
                "Copy last reply",
                "Copy the last assistant reply",
                "Ctrl+Shift+Y",
                &["copy", "clipboard", "reply"],
            ),
            PaletteItem::new(
                "cmd:/explain",
                "Explain selection",
                "Explain selected text, the draft, or the last command",
                "Ctrl+Shift+E",
                &["explain", "selection", "command"],
            ),
            PaletteItem::new(
                "cmd:/tool",
                "Expand tool output",
                "Expand the last tool output",
                "/tool",
                &["tool", "expand", "output"],
            ),
            PaletteItem::new(
                "cmd:/clear",
                "Clear transcript",
                "Clear the visible transcript",
                "/clear",
                &["clear", "reset", "transcript"],
            ),
            PaletteItem::new(
                "cmd:/settings",
                "Open settings",
                "Theme, motion, mouse, notifications",
                "Ctrl+,",
                &["settings", "preferences", "config"],
            ),
            PaletteItem::new(
                "cmd:/theme",
                "Cycle theme",
                "Cycle the colour theme",
                "/theme",
                &["theme", "colour", "color"],
            ),
            PaletteItem::new(
                "cmd:/theme picker",
                "Browse themes",
                "Preview themes live and switch with Enter",
                "/theme picker",
                &["theme", "picker", "preview", "colour", "color", "palette"],
            ),
            PaletteItem::new(
                "cmd:/theme editor",
                "Edit theme",
                "Tune colour tokens and save a custom theme",
                "/theme editor",
                &["theme", "editor", "custom", "colour", "color", "palette"],
            ),
            PaletteItem::new(
                "cmd:/images",
                "Preview attached image",
                "Show an attached PNG inline with kitty or sixel",
                "/images",
                &["image", "preview", "picture", "inline", "kitty", "sixel"],
            ),
            PaletteItem::new(
                "cmd:/language",
                "Language",
                "Show or set the interface language (en, es, de, fr)",
                "/language",
                &[
                    "language",
                    "locale",
                    "i18n",
                    "translate",
                    "idioma",
                    "sprache",
                ],
            ),
            PaletteItem::new(
                "cmd:/screen-reader",
                "Screen reader mode",
                "High contrast, reduced motion, and reply announcements",
                "/screen-reader",
                &[
                    "accessibility",
                    "a11y",
                    "screen",
                    "reader",
                    "contrast",
                    "announce",
                ],
            ),
            PaletteItem::new(
                "cmd:/mouse",
                "Toggle mouse capture",
                "Turn mouse capture on or off",
                "/mouse",
                &["mouse", "capture"],
            ),
            PaletteItem::new(
                "cmd:/animations",
                "Toggle reduced motion",
                "Turn animations down",
                "/animations",
                &["animations", "motion", "reduced"],
            ),
            PaletteItem::new(
                "cmd:/quit",
                "Quit Tipple",
                "Exit the TUI",
                "/quit",
                &["quit", "exit", "close"],
            ),
            PaletteItem::new(
                "help",
                "Keybinding help",
                "Show keys and shortcuts",
                "?",
                &["help", "keys", "shortcuts", "bindings"],
            ),
            PaletteItem::new(
                "tab.files",
                "Panel: Files",
                "Side panel workspace files",
                "1",
                &["panel", "tab", "files", "sidebar"],
            ),
            PaletteItem::new(
                "tab.diff",
                "Panel: Diff",
                "Side panel workspace changes",
                "2",
                &["panel", "tab", "diff", "sidebar"],
            ),
            PaletteItem::new(
                "tab.todo",
                "Panel: Todo",
                "Side panel todo list",
                "3",
                &["panel", "tab", "todo", "sidebar"],
            ),
            PaletteItem::new(
                "tab.usage",
                "Panel: Usage",
                "Side panel usage ledger",
                "4",
                &["panel", "tab", "usage", "sidebar"],
            ),
            PaletteItem::new(
                "tab.sessions",
                "Panel: Sessions",
                "Side panel session list",
                "6",
                &["panel", "tab", "sessions", "sidebar"],
            ),
            PaletteItem::new(
                "tab.jobs",
                "Panel: Jobs",
                "Side panel background jobs",
                "7",
                &["panel", "tab", "jobs", "background", "sidebar"],
            ),
            PaletteItem::new(
                "tab.map",
                "Panel: Map",
                "Side panel repository map",
                "8",
                &[
                    "panel",
                    "tab",
                    "map",
                    "repo",
                    "symbols",
                    "dependencies",
                    "sidebar",
                ],
            ),
        ];
        let agent_rows: Vec<(String, String)> = if self.agents.is_empty() {
            BUILTIN_AGENTS
                .iter()
                .map(|(name, description)| ((*name).to_string(), (*description).to_string()))
                .collect()
        } else {
            self.agents.clone()
        };
        for (name, description) in agent_rows {
            let title = format!("Agent: {name}");
            let id = format!("agent:{name}");
            let keywords = vec!["agent", "mode", name.as_str()];
            items.push(PaletteItem::new(
                &id,
                &title,
                &description,
                "Ctrl+G",
                &keywords,
            ));
        }
        for (name, description) in &self.skills {
            let title = format!("Skill: {name}");
            let id = format!("skill:{name}");
            items.push(PaletteItem::new(
                &id,
                &title,
                description,
                "/skill",
                &["skill", "run", name.as_str()],
            ));
        }
        items.extend(palette_theme_items(
            &crate::theme::theme_names(),
            &self.theme_name,
        ));
        items
    }

    pub fn command_palette_matches(&self) -> Vec<crate::palette::PaletteItem> {
        let query = self
            .command_palette
            .as_ref()
            .map(|palette| palette.query.as_str())
            .unwrap_or("");
        crate::palette::rank_items(query, &self.command_palette_items(), &self.palette_recent)
    }

    pub fn command_palette_index(&self) -> usize {
        let len = self.command_palette_matches().len();
        if len == 0 {
            0
        } else {
            self.command_palette
                .as_ref()
                .map(|palette| palette.selected.min(len - 1))
                .unwrap_or(0)
        }
    }

    pub fn open_command_palette(&mut self) {
        self.command_palette = Some(CommandPalette {
            query: String::new(),
            selected: 0,
        });
    }

    fn handle_command_palette_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut palette) = self.command_palette.clone() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc => {
                self.command_palette = None;
                return Vec::new();
            }
            KeyCode::Up => {
                palette.selected = self.command_palette_index().saturating_sub(1);
            }
            KeyCode::Down => {
                let len = self.command_palette_matches().len();
                let current = self.command_palette_index();
                if current + 1 < len {
                    palette.selected = current + 1;
                } else {
                    palette.selected = current;
                }
            }
            KeyCode::Enter => {
                let chosen = self
                    .command_palette_matches()
                    .get(self.command_palette_index())
                    .cloned();
                self.command_palette = None;
                if let Some(item) = chosen {
                    crate::palette::remember(&mut self.palette_recent, &item.id);
                    return self.run_palette_action(&item.id);
                }
                return Vec::new();
            }
            KeyCode::Backspace => {
                palette.query.pop();
                palette.selected = 0;
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                palette.query.push(ch);
                palette.selected = 0;
            }
            _ => {}
        }
        self.command_palette = Some(palette);
        Vec::new()
    }

    pub fn run_palette_action(&mut self, id: &str) -> Vec<Effect> {
        if let Some(command) = id.strip_prefix("cmd:") {
            return self.execute_command(command);
        }
        if let Some(name) = id.strip_prefix("agent:") {
            return self.set_agent_from_command(name);
        }
        if let Some(name) = id.strip_prefix("skill:") {
            return self.run_skill_from_command(name);
        }
        if let Some(name) = id.strip_prefix("theme:") {
            self.set_theme(name);
            return vec![Effect::SaveTheme {
                theme: self.theme_name.clone(),
            }];
        }
        if let Some(tab) = id.strip_prefix("tab.") {
            self.tab = match tab {
                "files" => SideTab::Files,
                "diff" => SideTab::Diff,
                "todo" => SideTab::Todo,
                "git" => SideTab::Git,
                "jobs" => SideTab::Jobs,
                "map" => SideTab::Map,
                _ => SideTab::Usage,
            };
            self.sidebar_open = true;
            if self.tab == SideTab::Usage {
                return vec![Effect::RefreshUsage];
            }
            if self.tab == SideTab::Jobs {
                return vec![Effect::RefreshJobs];
            }
            if self.tab == SideTab::Map {
                return vec![Effect::RefreshMap];
            }
            return Vec::new();
        }
        match id {
            "model.pick" => {
                self.model_picker = Some(ModelPicker {
                    filter: String::new(),
                    selected: 0,
                });
                Vec::new()
            }
            "help" => {
                self.help_open = true;
                Vec::new()
            }
            "session.new" => self.execute_command("/new"),
            "session.switch" | "session.search" => self.execute_command("/sessions"),
            _ => Vec::new(),
        }
    }

    pub fn filtered_models(&self) -> Vec<&ModelOption> {
        let filter = self
            .model_picker
            .as_ref()
            .map(|picker| picker.filter.to_ascii_lowercase())
            .unwrap_or_default();
        self.models
            .iter()
            .filter(|model| {
                filter.is_empty()
                    || model.id.to_ascii_lowercase().contains(&filter)
                    || model.provider.to_ascii_lowercase().contains(&filter)
            })
            .collect()
    }

    pub fn picker_index(&self) -> usize {
        let len = self.filtered_models().len();
        let selected = self
            .model_picker
            .as_ref()
            .map(|picker| picker.selected)
            .unwrap_or(0);
        if len == 0 {
            0
        } else {
            selected.min(len - 1)
        }
    }

    pub fn last_assistant_text(&self) -> Option<String> {
        self.messages
            .iter()
            .rev()
            .find(|message| message.role == Role::Assistant)
            .map(|message| message.text())
            .filter(|text| !text.trim().is_empty())
    }

    fn toggle_latest_bookmark(&mut self) -> Vec<Effect> {
        let target = self.messages.iter().rposition(|message| {
            message.role == Role::Assistant && !message.text().trim().is_empty()
        });
        match target {
            Some(index) => self.toggle_bookmark(index),
            None => {
                self.info = Some("no assistant message to bookmark".to_string());
                Vec::new()
            }
        }
    }

    fn toggle_bookmark(&mut self, index: usize) -> Vec<Effect> {
        if index >= self.messages.len() {
            return Vec::new();
        }
        if let Some(position) = self.bookmarks.iter().position(|value| *value == index) {
            self.bookmarks.remove(position);
            self.bookmark_cursor = 0;
            self.info = Some(format!("removed bookmark on message {}", index + 1));
            return vec![Effect::RemoveBookmark {
                message_index: index,
            }];
        }
        self.bookmarks.push(index);
        self.bookmarks.sort_unstable();
        self.bookmark_cursor = 0;
        let label: String = self.messages[index]
            .text()
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(48)
            .collect();
        self.info = Some(format!("bookmarked message {}", index + 1));
        vec![Effect::AddBookmark {
            message_index: index,
            label,
        }]
    }

    fn jump_next_bookmark(&mut self) -> Vec<Effect> {
        let valid: Vec<usize> = self
            .bookmarks
            .iter()
            .copied()
            .filter(|index| *index < self.messages.len())
            .collect();
        if valid.is_empty() {
            self.info = Some("no bookmarks in this transcript (b to add one)".to_string());
            return Vec::new();
        }
        let position = self.bookmark_cursor % valid.len();
        let index = valid[position];
        self.bookmark_cursor = position + 1;
        self.jump_target = Some(index);
        self.scroll_from_bottom = 0;
        self.focus = Focus::Transcript;
        self.info = Some(format!(
            "bookmark {}/{} · message {}",
            position + 1,
            valid.len(),
            index + 1
        ));
        Vec::new()
    }

    fn copy_last_reply(&mut self) {
        match self.last_assistant_text() {
            Some(text) => {
                self.copy_selection(text);
                self.info = Some("copied last reply".to_string());
            }
            None => {
                self.info = Some("no assistant reply to copy".to_string());
            }
        }
    }

    pub fn last_tool_command(&self) -> Option<String> {
        for message in self.messages.iter().rev() {
            for part in message.parts.iter().rev() {
                if let Part::Tool(call) = part {
                    let text = if call.summary.trim().is_empty() {
                        call.output.trim()
                    } else {
                        call.summary.trim()
                    };
                    if !text.is_empty() {
                        return Some(text.to_string());
                    }
                }
            }
        }
        None
    }

    fn submit_prompt(&mut self, prompt: String) -> Vec<Effect> {
        if self
            .history
            .last()
            .map(|last| last != &prompt)
            .unwrap_or(true)
        {
            self.history.push(prompt.clone());
        }
        self.history_pos = None;
        self.history_draft = None;
        self.input.clear();
        self.cursor = 0;
        self.mention = None;
        self.pasted_note = None;
        self.turn_started_ms = self.elapsed_ms;
        self.had_user_message = true;
        self.messages.push(Message {
            role: Role::User,
            parts: vec![Part::Text(prompt.clone())],
            streaming: false,
            timestamp: now_millis(),
        });
        self.status = Status::Streaming;
        self.scroll_from_bottom = 0;
        self.safeguard_banner = None;
        vec![Effect::Submit(prompt)]
    }

    fn explain_text(&mut self, text: &str) -> Vec<Effect> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.info = Some("nothing selected to explain".to_string());
            return Vec::new();
        }
        let prompt = explain_prompt(trimmed);
        if self.is_streaming() {
            self.set_input(&prompt);
            self.info = Some("turn in progress: explanation prompt placed in composer".to_string());
            return Vec::new();
        }
        self.info = Some("explaining selection".to_string());
        self.submit_prompt(prompt)
    }

    fn explain_context(&mut self) -> Vec<Effect> {
        if let Some(text) = self.visual_text() {
            self.visual = None;
            return self.explain_text(&text);
        }
        let draft = self.input.trim().to_string();
        let source = if !draft.is_empty() {
            Some(draft)
        } else if let Some(command) = self.last_tool_command() {
            Some(command)
        } else {
            self.last_code_block()
        };
        match source {
            Some(text) => self.explain_text(&text),
            None => {
                self.info = Some(
                    "nothing to explain: type text or select transcript blocks with v".to_string(),
                );
                Vec::new()
            }
        }
    }

    pub fn filtered_skills(&self) -> Vec<(String, String)> {
        let query = self
            .skill_picker
            .as_ref()
            .map(|picker| picker.query.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if query.is_empty() {
            return self.skills.clone();
        }
        let mut matches: Vec<(i32, (String, String))> = self
            .skills
            .iter()
            .filter_map(|(name, description)| {
                let name_score = crate::mentions::fuzzy_score(&query, name);
                let description_score = crate::mentions::fuzzy_score(&query, description);
                name_score
                    .map(|score| score + 100)
                    .or(description_score)
                    .map(|score| (score, (name.clone(), description.clone())))
            })
            .collect();
        matches.sort_by(|left, right| {
            right
                .0
                .cmp(&left.0)
                .then_with(|| left.1 .0.cmp(&right.1 .0))
        });
        matches.into_iter().map(|(_, entry)| entry).collect()
    }

    pub fn skill_picker_index(&self) -> usize {
        let len = self.filtered_skills().len();
        if len == 0 {
            0
        } else {
            self.skill_picker
                .as_ref()
                .map(|picker| picker.selected.min(len - 1))
                .unwrap_or(0)
        }
    }

    fn run_skill_from_command(&mut self, argument: &str) -> Vec<Effect> {
        let name = argument.trim().to_ascii_lowercase();
        if name.is_empty() {
            if self.skills.is_empty() {
                self.messages.push(Message::new(
                    Role::System,
                    "no skills loaded (add SKILL.md folders under .tippletree/skills or ~/.config/tippletree/skills)".to_string(),
                ));
                self.scroll_from_bottom = 0;
                return Vec::new();
            }
            self.skill_picker = Some(SkillPicker {
                query: String::new(),
                selected: 0,
            });
            return Vec::new();
        }
        if let Some((name, _)) = self
            .skills
            .iter()
            .find(|(skill, _)| skill.eq_ignore_ascii_case(&name))
        {
            return vec![Effect::RunSkill(name.clone())];
        }
        let available: Vec<&str> = self
            .skills
            .iter()
            .map(|(skill, _)| skill.as_str())
            .collect();
        self.messages.push(Message::new(
            Role::System,
            format!(
                "unknown skill: {name} (available: {})",
                if available.is_empty() {
                    "none".to_string()
                } else {
                    available.join(", ")
                }
            ),
        ));
        self.scroll_from_bottom = 0;
        Vec::new()
    }

    fn handle_skill_picker_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut picker) = self.skill_picker.take() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc => return Vec::new(),
            KeyCode::Up => {
                picker.selected = picker.selected.saturating_sub(1);
                self.skill_picker = Some(picker);
            }
            KeyCode::Down => {
                if picker.selected + 1 < self.filtered_skills().len() {
                    picker.selected += 1;
                }
                self.skill_picker = Some(picker);
            }
            KeyCode::Enter => {
                self.skill_picker = Some(picker.clone());
                let chosen = self
                    .filtered_skills()
                    .get(picker.selected)
                    .map(|(name, _)| name.clone());
                self.skill_picker = None;
                if let Some(name) = chosen {
                    return vec![Effect::RunSkill(name)];
                }
            }
            KeyCode::Backspace => {
                picker.query.pop();
                picker.selected = 0;
                self.skill_picker = Some(picker);
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                picker.query.push(ch);
                picker.selected = 0;
                self.skill_picker = Some(picker);
            }
            _ => {
                self.skill_picker = Some(picker);
            }
        }
        Vec::new()
    }

    pub fn terminal_title(&self) -> String {
        if self.screen_reader {
            let state = if self.approval.is_some() {
                self.language.t("a11y.awaiting_approval")
            } else if self.review.is_some() || self.second_opinion.is_some() {
                self.language.t("a11y.awaiting_review")
            } else if self.is_streaming() {
                self.language.t("status.streaming")
            } else {
                self.language.t("status.idle")
            };
            return format!("Tipple · {state}");
        }
        if let Some(title) = self.session_title() {
            return format!("Tipple · {title}");
        }
        if let Some(prompt) = self
            .messages
            .iter()
            .find(|message| message.role == Role::User)
            .map(|message| message.text())
        {
            let snippet: String = prompt
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("")
                .trim()
                .chars()
                .take(40)
                .collect();
            if !snippet.is_empty() {
                return format!("Tipple · {snippet}");
            }
        }
        "Tipple".to_string()
    }

    pub fn transcript_markdown(&self) -> String {
        let mut out = String::from("# Tipple transcript\n\n");
        if let Some(title) = self.session_title() {
            out.push_str(&format!("Session: {title}\n\n"));
        }
        for message in &self.messages {
            let heading = match message.role {
                Role::User => "## User",
                Role::Assistant => "## Assistant",
                Role::Tool => "## Tool",
                Role::System => "## System",
                Role::Divider => continue,
            };
            out.push_str(heading);
            out.push_str("\n\n");
            for part in &message.parts {
                match part {
                    Part::Text(text) => {
                        out.push_str(text.trim_end());
                        out.push_str("\n\n");
                    }
                    Part::Reasoning(text) => {
                        out.push_str("<details><summary>reasoning</summary>\n\n");
                        out.push_str(text.trim_end());
                        out.push_str("\n\n</details>\n\n");
                    }
                    Part::Tool(call) => {
                        out.push_str(&format!("- `{}` {}\n", call.name, call.summary));
                    }
                    Part::Subagent(subagent) => {
                        out.push_str(&format!(
                            "- subagent `{}`: {}\n",
                            subagent.id,
                            subagent.text.lines().next().unwrap_or("")
                        ));
                    }
                }
            }
            out.push('\n');
        }
        out
    }

    fn export_transcript(&mut self, argument: &str) {
        let mut path = if argument.trim().is_empty() {
            "tipple-transcript.md".to_string()
        } else {
            argument.trim().to_string()
        };
        if path.eq_ignore_ascii_case("html") {
            path = "tipple-transcript.html".to_string();
        } else if path.eq_ignore_ascii_case("pdf") {
            path = "tipple-transcript.pdf".to_string();
        }
        let lower_path = path.to_ascii_lowercase();
        let wants_html = lower_path.ends_with(".html");
        let wants_pdf = lower_path.ends_with(".pdf");
        let contents: Vec<u8> = if wants_pdf {
            crate::export_pdf::render_transcript_pdf(self)
        } else if wants_html {
            crate::export_html::render_transcript_html(self, &self.theme).into_bytes()
        } else {
            self.transcript_markdown().into_bytes()
        };
        let resolved = if std::path::Path::new(&path).is_absolute() || self.cwd.is_empty() {
            std::path::PathBuf::from(&path)
        } else {
            std::path::Path::new(&self.cwd).join(&path)
        };
        match std::fs::write(&resolved, contents) {
            Ok(()) => {
                self.messages.push(Message::new(
                    Role::System,
                    format!("exported transcript to {}", resolved.display()),
                ));
                self.scroll_from_bottom = 0;
            }
            Err(err) => {
                self.messages
                    .push(Message::new(Role::System, format!("export failed: {err}")));
                self.scroll_from_bottom = 0;
            }
        }
    }

    pub fn take_completion_notice(&mut self) -> Option<String> {
        self.pending_completion.take()
    }

    pub fn cwd_label(&self) -> String {
        short_path(&self.cwd)
    }

    pub fn workspace_name(&self) -> String {
        if self.cwd.trim().is_empty() {
            return "new".to_string();
        }
        std::path::Path::new(&self.cwd)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.cwd.clone())
    }

    pub fn change_workspace(&mut self, raw: &str) -> Vec<Effect> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Vec::new();
        }
        let resolved = crate::workspaces::expand_path(&self.cwd, raw);
        if !resolved.is_dir() {
            self.info = Some(format!("not a directory: {}", resolved.display()));
            return Vec::new();
        }
        let path = resolved.display().to_string();
        if path == self.cwd {
            self.info = Some("already in this workspace".to_string());
            return Vec::new();
        }
        self.cwd = path.clone();
        crate::workspaces::push_recent(&mut self.workspace_recents, &path);
        self.git_branch = None;
        self.git_dirty = 0;
        self.git_entries.clear();
        self.git_branches.clear();
        self.git_stashes.clear();
        self.git_conflicts.clear();
        self.git_operation = None;
        self.staged_diff.clear();
        self.last_diagnostics = None;
        self.memory_entries = crate::memory::load_entries(&self.cwd);
        vec![Effect::ChangeWorkspace(path)]
    }

    fn handle_workspace_picker_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut picker) = self.workspace_picker.clone() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc => {
                self.workspace_picker = None;
                return Vec::new();
            }
            KeyCode::Up => {
                picker.selected = picker.selected_index().saturating_sub(1);
                self.workspace_picker = Some(picker);
            }
            KeyCode::Down => {
                let len = picker.visible_entries().len();
                let current = picker.selected_index();
                if current + 1 < len {
                    picker.selected = current + 1;
                }
                self.workspace_picker = Some(picker);
            }
            KeyCode::Tab | KeyCode::Right => {
                let entry = picker.selected_entry();
                if let Some(entry) = entry {
                    if entry.kind != crate::workspaces::WorkspaceEntryKind::Current
                        && crate::workspaces::browse_into(&mut picker, &entry.path)
                    {
                        self.workspace_picker = Some(picker);
                        return Vec::new();
                    }
                }
                self.workspace_picker = Some(picker);
            }
            KeyCode::Left => {
                crate::workspaces::go_parent(&mut picker);
                self.workspace_picker = Some(picker);
            }
            KeyCode::Backspace => {
                if picker.query.is_empty() {
                    crate::workspaces::go_parent(&mut picker);
                } else {
                    picker.query.pop();
                    picker.selected = 0;
                }
                self.workspace_picker = Some(picker);
            }
            KeyCode::Enter => {
                let path = picker.selected_path();
                self.workspace_picker = None;
                if let Some(path) = path {
                    return self.change_workspace(&path);
                }
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                picker.query.push(ch);
                picker.selected = 0;
                self.workspace_picker = Some(picker);
            }
            _ => {
                self.workspace_picker = Some(picker);
            }
        }
        Vec::new()
    }

    pub fn cycle_agent(&mut self) -> Vec<Effect> {
        if self.agents.is_empty() {
            return Vec::new();
        }
        let index = self
            .agents
            .iter()
            .position(|(name, _)| name == &self.agent)
            .map(|position| (position + 1) % self.agents.len())
            .unwrap_or(0);
        let name = self.agents[index].0.clone();
        self.agent = name.clone();
        vec![Effect::SetAgent(name)]
    }

    pub fn session_title(&self) -> Option<String> {
        let current = self.session_id.as_str();
        if current.is_empty() {
            return None;
        }
        self.sessions
            .iter()
            .find(|entry| entry.id == current)
            .and_then(|entry| entry.title.clone())
            .filter(|title| !title.trim().is_empty())
    }

    pub fn session_picker_index(&self) -> usize {
        let selected = self
            .session_picker
            .as_ref()
            .map(|picker| picker.selected)
            .unwrap_or(0);
        if self.session_search.is_empty() {
            selected.min(self.sessions.len())
        } else {
            selected.min(self.session_search_results.len().saturating_sub(1))
        }
    }

    pub fn set_models(&mut self, models: Vec<ModelOption>) {
        if !models.is_empty() {
            self.models = models;
            let max = self.filtered_models().len().saturating_sub(1);
            if let Some(picker) = self.model_picker.as_mut() {
                picker.selected = picker.selected.min(max);
            }
        }
    }

    pub fn start_onboarding(&mut self, providers: Vec<String>) {
        if providers.is_empty() {
            return;
        }
        let provider_index = 0;
        let provider = providers[provider_index].clone();
        let models: Vec<ModelOption> = self
            .models
            .iter()
            .filter(|model| model.provider == provider)
            .cloned()
            .collect();
        self.onboarding = Some(Onboarding {
            step: OnboardingStep::Provider,
            providers,
            provider_index,
            api_key: String::new(),
            models,
            model_index: 0,
            channel_index: 0,
        });
    }

    pub fn set_theme(&mut self, name: &str) {
        let theme = theme_by_name(name);
        self.theme = if self.no_color {
            crate::theme::monochrome(theme)
        } else {
            theme
        };
        self.theme_name = self.theme.name.to_string();
    }

    pub fn onboarding_models_for(&self, provider: &str) -> Vec<ModelOption> {
        let models: Vec<ModelOption> = self
            .models
            .iter()
            .filter(|model| model.provider == provider)
            .cloned()
            .collect();
        if models.is_empty() {
            vec![ModelOption {
                provider: provider.to_string(),
                id: "default".to_string(),
            }]
        } else {
            models
        }
    }

    pub fn update_layout(&mut self, area: Rect) {
        self.pane_rects = Some(crate::ui::layout(
            area,
            crate::ui::composer_height(self),
            self.sidebar_open,
            self.sidebar_width,
        ));
    }

    fn mark_overlay(&mut self, open: bool) {
        if open {
            if self.overlay_since.is_none() {
                self.overlay_since = Some(self.elapsed_ms);
            }
        } else {
            self.overlay_since = None;
        }
    }

    fn sync_overlay(&mut self) {
        let open = self.approval.is_some()
            || self.review.is_some()
            || self.command_palette.is_some()
            || self.workspace_picker.is_some()
            || self.memory_overlay.is_some()
            || self.permissions_overlay.is_some()
            || self.theme_editor.is_some()
            || self.theme_picker.is_some()
            || self.image_overlay.is_some()
            || self.model_picker.is_some()
            || self.help_open
            || self.session_picker.is_some()
            || self.workspace_search.is_some()
            || self.rewind_picker.is_some()
            || self.rewind_confirm.is_some()
            || self.onboarding.is_some()
            || self.settings_open
            || self.palette_active();
        self.mark_overlay(open);
    }

    pub fn copy_blocks(&self) -> Vec<CopyBlock> {
        let mut blocks = Vec::new();
        for (message_index, message) in self.messages.iter().enumerate() {
            for part in &message.parts {
                match part {
                    Part::Text(text) => {
                        if !text.trim().is_empty() {
                            blocks.push(CopyBlock {
                                label: role_label_for_copy(message.role),
                                text: text.clone(),
                                message_index,
                            });
                        }
                    }
                    Part::Reasoning(text) => {
                        if !text.trim().is_empty() {
                            blocks.push(CopyBlock {
                                label: "thinking".to_string(),
                                text: text.clone(),
                                message_index,
                            });
                        }
                    }
                    Part::Tool(call) => {
                        if !call.output.trim().is_empty() {
                            blocks.push(CopyBlock {
                                label: format!("tool:{}", call.name),
                                text: call.output.clone(),
                                message_index,
                            });
                        }
                    }
                    Part::Subagent(subagent) => {
                        if !subagent.text.trim().is_empty() {
                            blocks.push(CopyBlock {
                                label: format!("subagent:{}", subagent.id),
                                text: subagent.text.clone(),
                                message_index,
                            });
                        }
                    }
                }
            }
        }
        blocks
    }

    pub fn visual_range(&self) -> Option<(usize, usize)> {
        let visual = self.visual.as_ref()?;
        let low = visual.anchor.min(visual.cursor);
        let high = visual.anchor.max(visual.cursor);
        Some((low, high))
    }

    pub fn visual_text(&self) -> Option<String> {
        let (low, high) = self.visual_range()?;
        let blocks = self.copy_blocks();
        if blocks.is_empty() {
            return None;
        }
        let high = high.min(blocks.len() - 1);
        let low = low.min(high);
        let mut out = String::new();
        for (index, block) in blocks.iter().enumerate().take(high + 1).skip(low) {
            if index > low {
                out.push_str("\n\n");
            }
            out.push_str(&block.text);
        }
        Some(out)
    }

    pub fn last_code_block(&self) -> Option<String> {
        for message in self.messages.iter().rev() {
            for part in message.parts.iter().rev() {
                if let Part::Text(text) = part {
                    if let Some(block) = extract_last_code_block(text) {
                        return Some(block);
                    }
                }
            }
        }
        None
    }

    pub fn copy_selection(&mut self, text: String) {
        self.clipboard = Some(text.clone());
        self.info = Some(format!("copied {} chars", text.chars().count()));
    }

    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    pub fn set_find_matches(&mut self, matches: Vec<usize>) {
        self.find_matches = matches;
        if let Some(find) = self.find.as_mut() {
            if self.find_matches.is_empty() {
                find.index = 0;
            } else {
                find.index = find.index.min(self.find_matches.len() - 1);
            }
        }
    }

    pub fn find_selected_line(&self) -> Option<usize> {
        let find = self.find.as_ref()?;
        self.find_matches.get(find.index).copied()
    }

    pub fn apply(&mut self, event: Event) -> Vec<Effect> {
        let previous_info = self.info.clone();
        let effects = self.apply_inner(event);
        if self.info != previous_info && self.info.is_some() {
            self.toast_started_ms = self.elapsed_ms;
        }
        if self.info.is_some() && self.elapsed_ms.saturating_sub(self.toast_started_ms) > 6_000 {
            self.info = None;
        }
        effects
    }

    fn apply_inner(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Tick(dt) => {
                self.elapsed_ms = self.elapsed_ms.saturating_add(dt);
                Vec::new()
            }
            Event::Key(key) => {
                let effects = self.handle_key(key);
                self.sync_overlay();
                effects
            }
            Event::Mouse(mouse) => self.handle_mouse(mouse),
            Event::Paste(text) => {
                if self.focus == Focus::Composer && self.model_picker.is_none() {
                    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                    if normalized.is_empty() {
                        return Vec::new();
                    }
                    self.insert_str(&normalized);
                    let lines = normalized.split('\n').count();
                    let chars = normalized.chars().count();
                    self.pasted_note = if lines > 1 {
                        Some(format!("pasted {lines} lines · {chars} chars"))
                    } else if chars > 80 {
                        Some(format!("pasted {chars} chars"))
                    } else {
                        None
                    };
                    self.refresh_mention();
                }
                Vec::new()
            }
            Event::Resize(width, height) => {
                let width = width.max(1);
                let height = height.max(1);
                self.terminal_size = (width, height);
                if self.pane_rects.is_some() {
                    self.update_layout(Rect::new(0, 0, width, height));
                }
                Vec::new()
            }
            Event::Focus(focused) => {
                self.focused = focused;
                if focused {
                    self.pending_completion = None;
                }
                Vec::new()
            }
            Event::App(app) => {
                self.apply_app(app);
                self.sync_overlay();
                Vec::new()
            }
        }
    }

    pub fn apply_app(&mut self, event: AppEvent) {
        match event {
            AppEvent::MessageStarted(role) => {
                self.messages.push(Message {
                    role,
                    parts: Vec::new(),
                    streaming: role == Role::Assistant || role == Role::Tool,
                    timestamp: now_millis(),
                });
                if role == Role::User {
                    self.info = None;
                    self.error_card = None;
                }
                self.scroll_from_bottom = 0;
            }
            AppEvent::Delta(text) => {
                let message = self.current_message();
                match message.parts.last_mut() {
                    Some(Part::Text(existing)) => existing.push_str(&text),
                    _ => message.parts.push(Part::Text(text)),
                }
                self.status = Status::Streaming;
            }
            AppEvent::ReasoningDelta(text) => {
                let message = self.current_message();
                match message.parts.last_mut() {
                    Some(Part::Reasoning(existing)) => existing.push_str(&text),
                    _ => message.parts.push(Part::Reasoning(text)),
                }
                self.status = Status::Streaming;
            }
            AppEvent::StreamReset { text, thinking } => {
                if let Some(message) = self.messages.last_mut() {
                    if message.role == Role::Assistant && message.streaming {
                        message
                            .parts
                            .retain(|part| !matches!(part, Part::Text(_) | Part::Reasoning(_)));
                        if !thinking.is_empty() {
                            message.parts.push(Part::Reasoning(thinking));
                        }
                        if !text.is_empty() {
                            message.parts.push(Part::Text(text));
                        }
                    }
                }
            }
            AppEvent::ToolCallStarted { name, summary } => {
                let started_ms = self.elapsed_ms;
                let detected = crate::fileopen::detect_in_tool(
                    &name,
                    &summary,
                    "",
                    std::path::Path::new(&self.cwd),
                );
                for reference in detected {
                    if !self.touched_files.contains(&reference.path) {
                        self.touched_files.push(reference.path);
                    }
                }
                let message = self.current_message();
                message.parts.push(Part::Tool(ToolCall {
                    name,
                    summary,
                    status: ToolStatus::Running,
                    output: String::new(),
                    expanded: false,
                    started_ms,
                    checkpoint_id: None,
                }));
                self.status = Status::Streaming;
            }
            AppEvent::ToolCallProgress(text) => {
                let message = self.current_message();
                for part in message.parts.iter_mut().rev() {
                    if let Part::Tool(call) = part {
                        call.output.push_str(&text);
                        break;
                    }
                }
            }
            AppEvent::ToolCallCompleted { ok } => {
                let message = self.current_message();
                for part in message.parts.iter_mut().rev() {
                    if let Part::Tool(call) = part {
                        if matches!(call.status, ToolStatus::Running | ToolStatus::Pending) {
                            call.status = if ok {
                                ToolStatus::Done
                            } else {
                                ToolStatus::Failed
                            };
                            if call.name == "diagnostics" {
                                self.last_diagnostics =
                                    Some(crate::diagnostics::summarize(&call.output));
                            }
                            break;
                        }
                    }
                }
            }
            AppEvent::SubagentEvent { subagent_id, text } => {
                let message = self.current_message();
                let existing = message.parts.iter_mut().rev().find_map(|part| match part {
                    Part::Subagent(subagent) if subagent.id == subagent_id => Some(subagent),
                    _ => None,
                });
                match existing {
                    Some(subagent) => subagent.text.push_str(&text),
                    None => message.parts.push(Part::Subagent(SubagentPart {
                        id: subagent_id,
                        text,
                        expanded: false,
                    })),
                }
                self.status = Status::Streaming;
            }
            AppEvent::Compacted { saved_tokens } => {
                self.messages.push(Message::new(
                    Role::Divider,
                    format!("context compacted · saved {saved_tokens} tokens"),
                ));
                self.scroll_from_bottom = 0;
            }
            AppEvent::TodoUpdated(items) => {
                self.todos = items;
            }
            AppEvent::FilesUpdated(files) => {
                self.files = files;
            }
            AppEvent::DiffUpdated(lines) => {
                self.diff = lines;
                self.sidebar_scroll = 0;
            }
            AppEvent::MessageCompleted => {
                let was_streaming = self.status == Status::Streaming;
                if let Some(message) = self.messages.last_mut() {
                    message.streaming = false;
                }
                self.status = Status::Idle;
                if was_streaming {
                    self.completion_started_ms = Some(self.elapsed_ms);
                }
                if was_streaming && self.screen_reader {
                    self.pending_completion = Some("Reply ready".to_string());
                } else if was_streaming
                    && self.notify
                    && !self.focused
                    && self.elapsed_ms.saturating_sub(self.turn_started_ms) >= LONG_TURN_MS
                {
                    self.pending_completion = Some(format!(
                        "Tipple finished after {:.1}s",
                        self.elapsed_ms.saturating_sub(self.turn_started_ms) as f64 / 1000.0
                    ));
                }
            }
            AppEvent::Usage {
                input_tokens,
                output_tokens,
                cost_micros,
            } => {
                self.input_tokens = input_tokens;
                self.output_tokens = output_tokens;
                self.cost_micros = cost_micros;
            }
            AppEvent::ContextUsage {
                used_tokens,
                window_tokens,
            } => {
                self.context_tokens = used_tokens;
                self.context_window = window_tokens;
            }
            AppEvent::Info(text) => {
                self.messages.push(Message::new(Role::System, text));
                self.scroll_from_bottom = 0;
            }
            AppEvent::PermissionRequested {
                request_id,
                tool,
                input,
            } => {
                let notice_tool = tool.clone();
                let prompt = ApprovalPrompt {
                    request_id,
                    tool,
                    input,
                };
                if self.approval.is_none() {
                    self.approval = Some(prompt);
                } else {
                    self.approval_queue.push(prompt);
                }
                self.status = Status::Streaming;
                if self.notify && !self.focused {
                    self.pending_completion =
                        Some(format!("Tipple needs approval for {notice_tool}"));
                }
            }
            AppEvent::ReviewRequested { request_id, change } => {
                self.review = Some(ReviewPrompt::new(request_id, change));
                self.status = Status::Streaming;
            }
            AppEvent::SecondOpinionStarted { provider, model } => {
                self.messages.push(Message::new(
                    Role::System,
                    format!("second opinion: reviewing with {provider}/{model}"),
                ));
                self.scroll_from_bottom = 0;
            }
            AppEvent::SecondOpinionReport(report) => {
                self.messages.push(Message::new(
                    Role::System,
                    format_second_opinion_report(&report),
                ));
                self.scroll_from_bottom = 0;
            }
            AppEvent::SecondOpinionWarning(message) => {
                self.messages.push(Message::new(
                    Role::System,
                    format!("second opinion warning: {message}"),
                ));
                self.scroll_from_bottom = 0;
            }
            AppEvent::SecondOpinionRequested { request_id, report } => {
                self.second_opinion = Some(SecondOpinionPrompt {
                    request_id,
                    report,
                    editing: false,
                    reason: String::new(),
                });
            }
            AppEvent::LongSessionUpdate {
                status,
                tick,
                remaining_secs,
                min_remaining_secs,
                cost_micros,
                report_path,
            } => {
                self.long_session = Some(LongSessionView {
                    status: status.clone(),
                    tick,
                    remaining_secs,
                    min_remaining_secs,
                    cost_micros,
                    report_path: report_path.clone(),
                });
                if status == "finished" && report_path.is_some() {
                    self.messages.push(Message::new(
                        Role::System,
                        format!(
                            "long session finished · {} tick(s) · report {}",
                            tick,
                            report_path.unwrap_or_default()
                        ),
                    ));
                    self.scroll_from_bottom = 0;
                }
            }
            AppEvent::SessionChanged { id } => {
                self.edit_rewind = None;
                if self.session_id != id {
                    if !self.session_id.is_empty() {
                        self.session_drafts
                            .insert(self.session_id.clone(), (self.input.clone(), self.cursor));
                    }
                    if let Some((draft, cursor)) = self.session_drafts.remove(&id) {
                        self.input = draft;
                        self.cursor = cursor;
                    } else {
                        self.input.clear();
                        self.cursor = 0;
                    }
                    self.mention = None;
                }
                self.session_id = id;
                if let Some(tab) = self.session_tabs.get_mut(self.active_tab) {
                    tab.session_id = self.session_id.clone();
                }
            }
            AppEvent::SessionsLoaded(entries) => {
                self.sessions = entries;
                if let Some(picker) = self.session_picker.as_mut() {
                    let max = self.sessions.len();
                    picker.selected = picker.selected.min(max);
                }
            }
            AppEvent::SessionRestored {
                id,
                messages,
                tokens,
                cost_micros,
            } => {
                self.edit_rewind = None;
                if self.session_id != id {
                    if !self.session_id.is_empty() {
                        self.session_drafts
                            .insert(self.session_id.clone(), (self.input.clone(), self.cursor));
                    }
                    if let Some((draft, cursor)) = self.session_drafts.remove(&id) {
                        self.input = draft;
                        self.cursor = cursor;
                    } else {
                        self.input.clear();
                        self.cursor = 0;
                    }
                    self.mention = None;
                }
                self.session_id = id;
                if let Some(tab) = self.session_tabs.get_mut(self.active_tab) {
                    tab.session_id = self.session_id.clone();
                }
                self.messages.clear();
                self.todos.clear();
                self.had_user_message = !messages.is_empty();
                for entry in messages {
                    self.messages.push(Message::new(entry.role, entry.text));
                }
                self.input_tokens = tokens;
                self.output_tokens = 0;
                self.cost_micros = cost_micros;
                self.status = Status::Idle;
                self.approval = None;
                self.approval_queue.clear();
                self.budget_warning = false;
                self.budget_exceeded = false;
                self.jump_target = None;
                self.scroll_from_bottom = 0;
            }
            AppEvent::RuntimeReady {
                provider,
                model,
                models,
            } => {
                self.provider = provider;
                self.model = model;
                self.set_models(models);
            }
            AppEvent::OnboardingRequired { providers } => {
                self.start_onboarding(providers);
            }
            AppEvent::WorkspaceFiles(files) => {
                self.workspace_files = files;
                self.refresh_mention();
            }
            AppEvent::TemplatesLoaded(templates) => {
                self.templates = templates;
            }
            AppEvent::SessionTitleChanged { id, title } => {
                if let Some(entry) = self.sessions.iter_mut().find(|entry| entry.id == id) {
                    entry.title = Some(title);
                }
            }
            AppEvent::ModelFallback { from, to, reason } => {
                self.model = to.clone();
                let suffix = if reason.trim().is_empty() {
                    String::new()
                } else {
                    format!(" · {}", reason.trim())
                };
                self.messages.push(Message::new(
                    Role::Divider,
                    format!("model fallback · {from} → {to}{suffix}"),
                ));
                self.scroll_from_bottom = 0;
            }
            AppEvent::HookDenied { tool, reason } => {
                self.messages.push(Message::new(
                    Role::System,
                    format!("hook denied {tool}: {}", reason.trim()),
                ));
                self.scroll_from_bottom = 0;
            }
            AppEvent::HooksLoaded(count) => {
                self.hooks_count = count;
            }
            AppEvent::AgentsLoaded(agents) => {
                if !agents.is_empty() {
                    self.agents = agents;
                }
            }
            AppEvent::AgentChanged(name) => {
                self.agent = name;
            }
            AppEvent::PermissionMode(mode) => {
                self.permission_mode = mode;
            }
            AppEvent::GitDetails {
                entries,
                staged_diff,
            } => {
                self.git_entries = entries;
                self.staged_diff = staged_diff;
            }
            AppEvent::GitPanel {
                branches,
                stashes,
                conflicts,
                operation,
            } => {
                self.git_branches = branches;
                self.git_stashes = stashes;
                self.git_conflicts = conflicts;
                self.git_operation = operation;
            }
            AppEvent::GitContext { cwd, branch, dirty } => {
                self.cwd = cwd;
                self.git_branch = branch;
                self.git_dirty = dirty;
            }
            AppEvent::ToolCheckpoint(id) => {
                let message = self.current_message();
                for part in message.parts.iter_mut().rev() {
                    if let Part::Tool(call) = part {
                        call.checkpoint_id = Some(id);
                        break;
                    }
                }
                self.checkpoints = self.checkpoints.saturating_add(1);
            }
            AppEvent::CheckpointsUpdated(count) => {
                self.checkpoints = count;
            }
            AppEvent::CheckpointsList(entries) => {
                self.checkpoints_overlay = Some(CheckpointsOverlay {
                    entries,
                    selected: 0,
                });
            }
            AppEvent::SearchResults { seq, output } => {
                if let Some(search) = self.workspace_search.as_mut() {
                    search.apply_output(seq, output);
                }
            }
            AppEvent::SkillsLoaded(skills) => {
                self.skills = skills;
                if self.skills.is_empty() {
                    self.skill_picker = None;
                } else {
                    let max = self.filtered_skills().len().saturating_sub(1);
                    if let Some(picker) = self.skill_picker.as_mut() {
                        picker.selected = picker.selected.min(max);
                    }
                }
            }
            AppEvent::SessionSearchResults(results) => {
                self.session_search_results = results;
                if let Some(picker) = self.session_picker.as_mut() {
                    let max = self.session_search_results.len().saturating_sub(1);
                    picker.selected = picker.selected.min(max);
                }
            }
            AppEvent::JumpToTurn(index) => {
                self.jump_target = Some(index);
                self.scroll_from_bottom = 0;
                self.focus = Focus::Transcript;
            }
            AppEvent::SessionBookmarks(indices) => {
                self.bookmarks = indices;
                self.bookmark_cursor = 0;
            }
            AppEvent::PrCreated {
                url,
                branch,
                summary,
            } => {
                self.last_pr = url;
                self.messages.push(Message::new(Role::System, summary));
                self.scroll_from_bottom = 0;
                let _ = branch;
            }
            AppEvent::PrReviewed { number, summary } => {
                let _ = number;
                self.messages.push(Message::new(Role::System, summary));
                self.scroll_from_bottom = 0;
            }
            AppEvent::CiWatchStatus(status) => {
                self.ci_watch = status;
            }
            AppEvent::CiWatchFinished(summary) => {
                self.ci_watch = None;
                self.messages.push(Message::new(Role::System, summary));
                self.scroll_from_bottom = 0;
            }
            AppEvent::IssueLoaded { text } => {
                self.messages.push(Message::new(Role::System, text));
                self.scroll_from_bottom = 0;
            }
            AppEvent::CommitFinished(text) => {
                self.messages.push(Message::new(Role::System, text));
                self.scroll_from_bottom = 0;
            }
            AppEvent::UpdateAvailable(notice) => {
                self.update_notice = Some(notice);
            }
            AppEvent::BudgetWarning {
                scope,
                spent_micros,
                cap_micros,
            } => {
                self.budget_warning = true;
                let cap_key = if scope == "daily" {
                    "daily_usd"
                } else {
                    "session_usd"
                };
                let percent = if cap_micros > 0 {
                    (spent_micros as f64 / cap_micros as f64) * 100.0
                } else {
                    100.0
                };
                self.messages.push(Message::new(
                    Role::System,
                    format!(
                        "budget warning: {scope} cap {percent:.0}% used ({} of {}) · raise [budget] {cap_key} in config.toml",
                        crate::usage::cost_text(spent_micros),
                        crate::usage::cost_text(cap_micros)
                    ),
                ));
                self.scroll_from_bottom = 0;
            }
            AppEvent::BudgetExceeded {
                scope,
                spent_micros,
                cap_micros,
            } => {
                self.budget_warning = true;
                self.budget_exceeded = true;
                self.status = Status::Idle;
                self.approval = None;
                self.approval_queue.clear();
                let cap_key = if scope == "daily" {
                    "daily_usd"
                } else {
                    "session_usd"
                };
                self.messages.push(Message::new(
                    Role::System,
                    format!(
                        "budget exceeded: {scope} cap {} reached ({} spent) · turn stopped · raise [budget] {cap_key} in config.toml and retry",
                        crate::usage::cost_text(cap_micros),
                        crate::usage::cost_text(spent_micros)
                    ),
                ));
                self.scroll_from_bottom = 0;
            }
            AppEvent::BudgetAsk {
                scope,
                spent_micros,
                cap_micros,
                threshold_micros,
            } => {
                self.budget_warning = true;
                self.status = Status::Idle;
                self.approval = None;
                self.approval_queue.clear();
                let percent = if cap_micros > 0 {
                    (spent_micros as f64 / cap_micros as f64) * 100.0
                } else {
                    100.0
                };
                self.messages.push(Message::new(
                    Role::System,
                    format!(
                        "budget ask: {scope} threshold {} reached ({} of {} cap, {percent:.0}% used) · turn paused · raise [budget] session_usd or ask_at in config.toml to continue",
                        crate::usage::cost_text(threshold_micros),
                        crate::usage::cost_text(spent_micros),
                        crate::usage::cost_text(cap_micros)
                    ),
                ));
                self.scroll_from_bottom = 0;
            }
            AppEvent::UsageLedger(view) => {
                self.usage = Some(view);
            }
            AppEvent::McpStatus(count) => {
                self.mcp_configured = count;
            }
            AppEvent::PermissionsLoaded(entries) => {
                self.permissions = entries;
                if let Some(overlay) = self.permissions_overlay.as_mut() {
                    if self.permissions.is_empty() {
                        overlay.selected = 0;
                    } else {
                        overlay.selected = overlay.selected.min(self.permissions.len() - 1);
                    }
                }
            }
            AppEvent::JobsUpdated { jobs, output } => {
                for job in &self.jobs {
                    if job.running {
                        self.jobs_running_seen.insert(job.id.clone());
                    }
                }
                let finished: Vec<(String, String, String)> = jobs
                    .iter()
                    .filter(|job| {
                        !job.running
                            && self.jobs_running_seen.contains(&job.id)
                            && !self.jobs_notified.contains(&job.id)
                    })
                    .map(|job| (job.id.clone(), job.status.clone(), job.command.clone()))
                    .collect();
                for (id, status, command) in finished {
                    self.jobs_notified.insert(id.clone());
                    if self.notify && !self.focused {
                        self.pending_completion =
                            Some(format!("Tipple job {id} {status} · {command}"));
                    }
                }
                self.jobs = jobs;
                self.jobs_output = output;
            }
            AppEvent::MapUpdated(map) => {
                self.map = Some(map);
            }
            AppEvent::SafeguardBlocked {
                rule,
                category,
                message,
                decision,
                tool,
            } => {
                let scope = tool
                    .map(|name| format!("tool {name}"))
                    .unwrap_or_else(|| "prompt".to_string());
                let label = if decision == "confirm" {
                    "needs confirmation"
                } else {
                    "blocked"
                };
                self.safeguard_banner =
                    Some(format!("Safeguard {label}: {rule} ({category}) · {scope}"));
                self.messages.push(Message::new(Role::System, message));
                self.scroll_from_bottom = 0;
            }
            AppEvent::CheckpointsReverted { count, paths } => {
                self.checkpoints = self.checkpoints.saturating_sub(count);
                let detail = if paths.is_empty() {
                    "no files changed".to_string()
                } else {
                    paths.join(", ")
                };
                self.messages.push(Message::new(
                    Role::System,
                    format!(
                        "undo · reverted {count} checkpoint{} · {detail}",
                        if count == 1 { "" } else { "s" }
                    ),
                ));
                self.scroll_from_bottom = 0;
            }
            AppEvent::TurnError(message) => {
                let provider = self.provider.clone();
                let friendly = crate::errors::classify_error(&message, Some(provider.as_str()));
                self.messages.push(Message::new(
                    Role::System,
                    format!("error: {}", friendly.headline),
                ));
                self.error_card = Some(friendly);
                self.status = Status::Idle;
                self.approval = None;
                self.approval_queue.clear();
                self.scroll_from_bottom = 0;
            }
        }
    }

    fn current_message(&mut self) -> &mut Message {
        let needs_new = match self.messages.last() {
            Some(message) => message.role != Role::Assistant,
            None => true,
        };
        if needs_new {
            self.messages.push(Message {
                role: Role::Assistant,
                parts: Vec::new(),
                streaming: true,
                timestamp: now_millis(),
            });
        }
        let index = self.messages.len().saturating_sub(1);
        &mut self.messages[index]
    }

    pub fn last_user_message_index(&self) -> Option<usize> {
        self.messages
            .iter()
            .rposition(|message| message.role == Role::User)
    }

    pub fn user_message_index_from_end(&self, count: usize) -> Option<usize> {
        self.messages
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, message)| message.role == Role::User)
            .nth(count.saturating_sub(1))
            .map(|(index, _)| index)
    }

    pub fn load_last_user_for_edit(&mut self) -> bool {
        if self.is_streaming() {
            return false;
        }
        let Some(index) = self.last_user_message_index() else {
            return false;
        };
        let text = self.messages[index].text();
        self.edit_rewind = Some(index);
        self.set_input(&text);
        self.focus = Focus::Composer;
        self.rewind_picker = None;
        true
    }

    fn rewind_preview(text: &str) -> String {
        let single: String = text.lines().next().unwrap_or("").chars().take(60).collect();
        if text.lines().count() > 1 || text.chars().count() > 60 {
            format!("{single}…")
        } else {
            single
        }
    }

    fn open_rewind_picker(&mut self) -> Vec<Effect> {
        if self.is_streaming() {
            self.messages.push(Message::new(
                Role::System,
                "cannot rewind while a turn is running".to_string(),
            ));
            self.scroll_from_bottom = 0;
            return Vec::new();
        }
        let targets: Vec<RewindTarget> = self
            .messages
            .iter()
            .enumerate()
            .filter(|(_, message)| message.role == Role::User)
            .map(|(index, message)| RewindTarget {
                index,
                preview: Self::rewind_preview(&message.text()),
                timestamp: message.timestamp,
            })
            .collect();
        if targets.is_empty() {
            self.messages.push(Message::new(
                Role::System,
                "no user messages to rewind to".to_string(),
            ));
            self.scroll_from_bottom = 0;
            return Vec::new();
        }
        let mut targets = targets;
        targets.reverse();
        self.rewind_picker = Some(RewindPicker {
            targets,
            selected: 0,
        });
        Vec::new()
    }

    fn begin_rewind(&mut self, index: usize) -> Vec<Effect> {
        if self.is_streaming() {
            self.messages.push(Message::new(
                Role::System,
                "cannot rewind while a turn is running".to_string(),
            ));
            self.scroll_from_bottom = 0;
            return Vec::new();
        }
        let Some(message) = self.messages.get(index) else {
            return Vec::new();
        };
        if message.role != Role::User {
            return Vec::new();
        }
        let text = message.text();
        let timestamp = message.timestamp;
        let later: Vec<CheckpointEntry> = if self.session_id.is_empty() {
            Vec::new()
        } else {
            tipple_tools::CheckpointStore::default_state()
                .list_checkpoints(&self.session_id)
                .unwrap_or_default()
                .into_iter()
                .filter(|record| record.timestamp > timestamp)
                .map(|record| CheckpointEntry {
                    id: record.id,
                    tool: record.tool,
                    path: record.path,
                    timestamp: record.timestamp,
                })
                .collect()
        };
        if let Some(earliest) = later.iter().min_by_key(|entry| entry.timestamp) {
            self.rewind_confirm = Some(RewindConfirm {
                keep: index,
                keep_user_messages: self.user_messages_before(index),
                text,
                checkpoints: later.len(),
                revert_checkpoint: earliest.id,
            });
            Vec::new()
        } else {
            self.execute_rewind(index, text, None)
        }
    }

    fn user_messages_before(&self, index: usize) -> usize {
        self.messages[..index.min(self.messages.len())]
            .iter()
            .filter(|message| message.role == Role::User)
            .count()
    }

    fn execute_rewind(
        &mut self,
        keep: usize,
        text: String,
        revert_checkpoint: Option<u64>,
    ) -> Vec<Effect> {
        let keep = keep.min(self.messages.len());
        let keep_user_messages = self.user_messages_before(keep);
        self.messages.truncate(keep);
        self.edit_rewind = None;
        self.rewind_picker = None;
        self.rewind_confirm = None;
        self.status = Status::Idle;
        self.scroll_from_bottom = 0;
        self.set_input(&text);
        self.focus = Focus::Composer;
        vec![Effect::Rewind {
            keep_user_messages,
            revert_checkpoint,
        }]
    }

    fn handle_rewind_picker_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(picker) = self.rewind_picker.as_mut() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc => {
                self.rewind_picker = None;
                Vec::new()
            }
            KeyCode::Up => {
                picker.selected = picker.selected.saturating_sub(1);
                Vec::new()
            }
            KeyCode::Down => {
                if picker.selected + 1 < picker.targets.len() {
                    picker.selected += 1;
                }
                Vec::new()
            }
            KeyCode::Enter => {
                let selected = picker.selected;
                let Some(target) = self
                    .rewind_picker
                    .as_ref()
                    .and_then(|picker| picker.targets.get(selected))
                    .cloned()
                else {
                    return Vec::new();
                };
                self.rewind_picker = None;
                self.begin_rewind(target.index)
            }
            _ => Vec::new(),
        }
    }

    fn handle_rewind_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(confirm) = self.rewind_confirm.clone() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.execute_rewind(confirm.keep, confirm.text, Some(confirm.revert_checkpoint))
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.execute_rewind(confirm.keep, confirm.text, None)
            }
            KeyCode::Esc => {
                self.rewind_confirm = None;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn save_active_tab(&mut self) {
        let title = self.session_title();
        let streaming = self.is_streaming();
        let Some(tab) = self.session_tabs.get_mut(self.active_tab) else {
            return;
        };
        tab.session_id = self.session_id.clone();
        tab.title = title;
        tab.messages = self.messages.clone();
        tab.input = self.input.clone();
        tab.cursor = self.cursor;
        tab.scroll_from_bottom = self.scroll_from_bottom;
        tab.input_tokens = self.input_tokens;
        tab.output_tokens = self.output_tokens;
        tab.cost_micros = self.cost_micros;
        tab.context_tokens = self.context_tokens;
        tab.context_window = self.context_window;
        tab.had_user_message = self.had_user_message;
        tab.todos = self.todos.clone();
        tab.streaming = streaming;
        tab.approval = self.approval.clone();
        tab.approval_queue = self.approval_queue.clone();
        tab.review = self.review.clone();
        tab.bookmarks = self.bookmarks.clone();
        tab.bookmark_cursor = self.bookmark_cursor;
        tab.second_opinion = self.second_opinion.clone();
        tab.touched_files = self.touched_files.clone();
        tab.touched_selected = self.touched_selected;
        tab.safeguard_banner = self.safeguard_banner.clone();
        tab.error_card = self.error_card.clone();
    }

    fn load_active_tab(&mut self, index: usize) {
        let Some(tab) = self.session_tabs.get(index).cloned() else {
            return;
        };
        self.active_tab = index;
        self.session_id = tab.session_id;
        self.messages = tab.messages;
        self.input = tab.input;
        self.cursor = tab.cursor;
        self.scroll_from_bottom = tab.scroll_from_bottom;
        self.input_tokens = tab.input_tokens;
        self.output_tokens = tab.output_tokens;
        self.cost_micros = tab.cost_micros;
        self.context_tokens = tab.context_tokens;
        self.context_window = tab.context_window;
        self.had_user_message = tab.had_user_message;
        self.todos = tab.todos;
        self.status = if tab.streaming {
            Status::Streaming
        } else {
            Status::Idle
        };
        self.history_pos = None;
        self.history_draft = None;
        self.edit_rewind = None;
        self.approval = tab.approval;
        self.approval_queue = tab.approval_queue;
        self.review = tab.review;
        self.bookmarks = tab.bookmarks;
        self.bookmark_cursor = tab.bookmark_cursor;
        self.second_opinion = tab.second_opinion;
        self.touched_files = tab.touched_files;
        self.touched_selected = tab.touched_selected;
        self.safeguard_banner = tab.safeguard_banner;
        self.error_card = tab.error_card;
        self.diff_review = None;
        self.find = None;
        self.visual = None;
        self.rewind_picker = None;
        self.rewind_confirm = None;
        self.tab_close_confirm = false;
        self.message_cache.clear();
        self.message_cache_key = None;
        self.file_links.clear();
        self.selected_file = 0;
    }

    pub fn open_new_tab(&mut self) -> Vec<Effect> {
        self.save_active_tab();
        let tab = SessionTab::empty(self.next_tab_id);
        self.next_tab_id += 1;
        self.session_tabs.push(tab);
        let index = self.session_tabs.len() - 1;
        self.active_tab = index;
        self.session_id.clear();
        self.messages.clear();
        self.input.clear();
        self.cursor = 0;
        self.scroll_from_bottom = 0;
        self.input_tokens = 0;
        self.output_tokens = 0;
        self.cost_micros = 0;
        self.context_tokens = 0;
        self.context_window = 0;
        self.completion_started_ms = None;
        self.had_user_message = false;
        self.todos.clear();
        self.status = Status::Idle;
        self.approval = None;
        self.approval_queue.clear();
        self.bookmarks.clear();
        self.bookmark_cursor = 0;
        self.review = None;
        self.second_opinion = None;
        self.diff_review = None;
        self.touched_files.clear();
        self.touched_selected = 0;
        self.safeguard_banner = None;
        self.error_card = None;
        self.find = None;
        self.visual = None;
        self.rewind_picker = None;
        self.rewind_confirm = None;
        self.tab_close_confirm = false;
        self.message_cache.clear();
        self.message_cache_key = None;
        self.file_links.clear();
        self.selected_file = 0;
        self.history_pos = None;
        self.history_draft = None;
        self.info = Some(format!("tab {} opened", self.session_tabs.len()));
        Vec::new()
    }

    pub fn switch_tab(&mut self, index: usize) -> Vec<Effect> {
        if index >= self.session_tabs.len() || index == self.active_tab {
            return Vec::new();
        }
        self.save_active_tab();
        self.load_active_tab(index);
        Vec::new()
    }

    fn cycle_tab(&mut self, delta: isize) -> Vec<Effect> {
        let len = self.session_tabs.len() as isize;
        if len <= 1 {
            return Vec::new();
        }
        let next = ((self.active_tab as isize + delta) % len + len) % len;
        self.switch_tab(next as usize)
    }

    pub fn request_close_tab(&mut self) -> Vec<Effect> {
        if self.is_streaming() {
            self.tab_close_confirm = true;
            self.info =
                Some("turn is streaming: press y to close and cancel, Esc to keep".to_string());
            return Vec::new();
        }
        self.close_active_tab(false)
    }

    pub fn close_active_tab(&mut self, _cancel_streaming: bool) -> Vec<Effect> {
        self.tab_close_confirm = false;
        self.save_active_tab();
        if self.session_tabs.len() <= 1 {
            self.session_tabs.clear();
            let tab = SessionTab::empty(self.next_tab_id);
            self.next_tab_id += 1;
            self.session_tabs.push(tab);
            self.active_tab = 0;
            self.session_id.clear();
            self.messages.clear();
            self.input.clear();
            self.cursor = 0;
            self.scroll_from_bottom = 0;
            self.input_tokens = 0;
            self.output_tokens = 0;
            self.cost_micros = 0;
            self.context_tokens = 0;
            self.context_window = 0;
            self.had_user_message = false;
            self.todos.clear();
            self.approval = None;
            self.approval_queue.clear();
            self.bookmarks.clear();
            self.bookmark_cursor = 0;
            self.review = None;
            self.second_opinion = None;
            self.diff_review = None;
            self.touched_files.clear();
            self.touched_selected = 0;
            self.safeguard_banner = None;
            self.error_card = None;
            self.status = Status::Idle;
            self.info = Some("tab closed; started a fresh session".to_string());
            return Vec::new();
        }
        self.session_tabs.remove(self.active_tab);
        let next = self.active_tab.min(self.session_tabs.len() - 1);
        self.active_tab = next;
        self.load_active_tab(next);
        Vec::new()
    }

    pub fn active_tab_id(&self) -> u64 {
        self.session_tabs
            .get(self.active_tab)
            .map(|tab| tab.id)
            .unwrap_or(1)
    }

    pub fn apply_tab_event(&mut self, tab_id: u64, event: AppEvent) {
        if tab_id == self.active_tab_id() {
            let streaming_update = match &event {
                AppEvent::MessageCompleted | AppEvent::TurnError(_) => Some(false),
                AppEvent::MessageStarted(_)
                | AppEvent::Delta(_)
                | AppEvent::ReasoningDelta(_)
                | AppEvent::ToolCallStarted { .. }
                | AppEvent::PermissionRequested { .. } => Some(true),
                _ => None,
            };
            self.apply_app(event);
            if let Some(update) = streaming_update {
                if let Some(tab) = self.session_tabs.get_mut(self.active_tab) {
                    tab.streaming = update;
                }
            }
            return;
        }
        if let Some(tab) = self.session_tabs.iter_mut().find(|tab| tab.id == tab_id) {
            tab.apply_event(event);
        }
    }

    pub fn tab_labels(&self) -> Vec<(String, bool, bool)> {
        let mut out = Vec::new();
        for (index, tab) in self.session_tabs.iter().enumerate() {
            let active = index == self.active_tab;
            let streaming = if active {
                self.is_streaming()
            } else {
                tab.streaming
            };
            let label = if active {
                let title = self.session_title();
                let mut view = tab.clone();
                view.title = title;
                view.messages = self.messages.clone();
                view.input = self.input.clone();
                view.session_id = self.session_id.clone();
                view.label()
            } else {
                tab.label()
            };
            out.push((label, active, streaming));
        }
        out
    }

    fn handle_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if self.keymap.matches(Action::Quit, &key) {
            if self.is_streaming() && !self.ctrl_c_pending {
                self.ctrl_c_pending = true;
                self.status = Status::Idle;
                self.approval = None;
                self.approval_queue.clear();
                if let Some(message) = self.messages.last_mut() {
                    message.streaming = false;
                }
                return vec![Effect::Interrupt];
            }
            self.quit = true;
            return vec![Effect::Quit];
        }
        if let Some(card) = self.error_card.clone() {
            if card.action_key == Some('a')
                && matches!(key.code, KeyCode::Char('a') | KeyCode::Char('A'))
                && !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT)
            {
                self.error_card = None;
                let provider = self.provider.clone();
                let env_name = tipple_config::env_var_for_provider(&provider);
                self.messages.push(Message::new(
                    Role::System,
                    format!(
                        "auth help: run `tipple auth set {provider} <key>` or export {env_name}, then retry"
                    ),
                ));
                self.scroll_from_bottom = 0;
                return Vec::new();
            }
            if key.code == KeyCode::Esc && self.input.is_empty() {
                self.error_card = None;
                return Vec::new();
            }
        }
        if self.keymap.matches(Action::NewTab, &key) {
            return self.open_new_tab();
        }
        if self.tab_close_confirm {
            return match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    self.close_active_tab(true)
                }
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                    self.tab_close_confirm = false;
                    self.info = None;
                    Vec::new()
                }
                _ => Vec::new(),
            };
        }
        if self.keymap.matches(Action::CloseTab, &key) {
            return self.request_close_tab();
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            if let KeyCode::Char(digit) = key.code {
                if let Some(index) = digit.to_digit(10).filter(|value| *value >= 1) {
                    return self.switch_tab(index as usize - 1);
                }
            }
        }
        if self.keymap.matches(Action::NextTab, &key) {
            return self.cycle_tab(1);
        }
        if self.keymap.matches(Action::PrevTab, &key) {
            return self.cycle_tab(-1);
        }
        if self.keymap.matches(Action::CommandPalette, &key) {
            self.open_command_palette();
            return Vec::new();
        }
        if self.leader_pending {
            self.leader_pending = false;
            return match key.code {
                KeyCode::Char('p') | KeyCode::Char('P') => {
                    self.open_command_palette();
                    Vec::new()
                }
                KeyCode::Char('m') | KeyCode::Char('M') => {
                    self.model_picker = Some(ModelPicker {
                        filter: String::new(),
                        selected: 0,
                    });
                    Vec::new()
                }
                KeyCode::Char('n') | KeyCode::Char('N') => self.execute_command("/new"),
                KeyCode::Char('s') | KeyCode::Char('S') => self.execute_command("/sessions"),
                KeyCode::Char('a') | KeyCode::Char('A') => self.cycle_agent(),
                KeyCode::Char('b') | KeyCode::Char('B') => {
                    self.sidebar_open = !self.sidebar_open;
                    if self.sidebar_open && self.tab == SideTab::Usage {
                        return vec![Effect::RefreshUsage];
                    }
                    Vec::new()
                }
                KeyCode::Char('t') | KeyCode::Char('T') => self.execute_command("/theme"),
                KeyCode::Char('?') | KeyCode::Char('/') => {
                    self.help_open = true;
                    Vec::new()
                }
                KeyCode::Esc => Vec::new(),
                _ => {
                    self.info = Some(
                        "leader: p palette · m model · n new · s sessions · a agent · b sidebar · t theme · ? help"
                            .to_string(),
                    );
                    Vec::new()
                }
            };
        }
        if self.command_palette.is_some() {
            return self.handle_command_palette_key(key);
        }
        if self.workspace_picker.is_some() {
            return self.handle_workspace_picker_key(key);
        }
        if self.memory_overlay.is_some() {
            return self.handle_memory_key(key);
        }
        if self.permissions_overlay.is_some() {
            return self.handle_permissions_key(key);
        }
        if self.theme_editor.is_some() {
            return self.handle_theme_editor_key(key);
        }
        if self.theme_picker.is_some() {
            return self.handle_theme_picker_key(key);
        }
        if self.image_overlay.is_some() {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                self.image_overlay = None;
                self.image_placement = None;
            }
            return Vec::new();
        }
        if self.onboarding.is_some() {
            return self.handle_onboarding_key(key);
        }
        if self.settings_open {
            return self.handle_settings_key(key);
        }
        if self.model_picker.is_some() {
            return self.handle_picker_key(key);
        }
        if self.keymap.matches(Action::Settings, &key)
            && self.session_picker.is_none()
            && !self.palette_active()
        {
            self.settings_open = true;
            self.settings_selected = 0;
            return Vec::new();
        }
        if self.keymap.matches(Action::Leader, &key) && self.model_picker.is_none() {
            self.leader_pending = true;
            self.info = Some(
                "leader: p palette · m model · n new · s sessions · a agent · b sidebar · t theme · ? help"
                    .to_string(),
            );
            return Vec::new();
        }
        if self.second_opinion.is_some() {
            return self.handle_second_opinion_key(key);
        }
        if self.review.is_some() {
            return self.handle_review_key(key);
        }
        if self.diff_review.is_some() {
            return self.handle_diff_review_key(key);
        }
        if self.approval.is_some() {
            return self.handle_approval_key(key);
        }
        if self.session_picker.is_some() {
            return self.handle_session_picker_key(key);
        }
        if self.keymap.matches(Action::ToggleSidebar, &key) && self.model_picker.is_none() {
            self.sidebar_open = !self.sidebar_open;
            if self.sidebar_open && self.tab == SideTab::Usage {
                return vec![Effect::RefreshUsage];
            }
            return Vec::new();
        }
        if self.keymap.matches(Action::CycleAgent, &key) && self.model_picker.is_none() {
            return self.cycle_agent();
        }
        if self.keymap.matches(Action::CopyLastReply, &key) {
            self.copy_last_reply();
            return Vec::new();
        }
        if self.keymap.matches(Action::ExplainSelection, &key) {
            return self.explain_context();
        }
        if self.keymap.matches(Action::WorkspaceSearch, &key) {
            return self.open_workspace_search(String::new());
        }
        if self.keymap.matches(Action::Find, &key) {
            self.find = Some(FindState {
                active: true,
                ..FindState::default()
            });
            self.find_matches.clear();
            self.focus = Focus::Transcript;
            return Vec::new();
        }
        if self.find.is_some() {
            return self.handle_find_key(key);
        }
        if self.visual.is_some() {
            return self.handle_visual_key(key);
        }
        if self.help_open {
            self.help_open = false;
            return Vec::new();
        }
        if self.skill_picker.is_some() {
            return self.handle_skill_picker_key(key);
        }
        if self.workspace_search.is_some() {
            return self.handle_search_key(key);
        }
        if self.rewind_picker.is_some() {
            return self.handle_rewind_picker_key(key);
        }
        if self.rewind_confirm.is_some() {
            return self.handle_rewind_confirm_key(key);
        }
        if self.checkpoints_overlay.is_some() {
            return self.handle_checkpoints_key(key);
        }
        if self.mention.is_some() {
            return self.handle_mention_key(key);
        }
        if self.palette_active() {
            return self.handle_palette_key(key);
        }
        self.ctrl_c_pending = false;
        if self.keymap.matches(Action::ClearTranscript, &key) {
            self.messages.clear();
            self.info = Some("cleared".to_string());
            return Vec::new();
        }
        if self.keymap.matches(Action::FocusToggle, &key) {
            self.focus = match self.focus {
                Focus::Composer => Focus::Transcript,
                Focus::Transcript => Focus::Composer,
            };
            return Vec::new();
        }

        match key.code {
            KeyCode::Esc => {
                if self.is_streaming() {
                    self.status = Status::Idle;
                    if let Some(message) = self.messages.last_mut() {
                        message.streaming = false;
                    }
                    return vec![Effect::Interrupt];
                } else if !self.input.is_empty() {
                    self.input.clear();
                    self.cursor = 0;
                    self.history_pos = None;
                    self.history_draft = None;
                    self.mention = None;
                    self.pasted_note = None;
                    self.edit_rewind = None;
                } else {
                    self.quit = true;
                    return vec![Effect::Quit];
                }
            }
            KeyCode::Char('q')
                if self.input.is_empty()
                    && !self.is_streaming()
                    && self.focus == Focus::Composer =>
            {
                self.quit = true;
                return vec![Effect::Quit];
            }
            _ if self.focus == Focus::Composer => {
                return self.handle_composer_key(key);
            }
            _ => return self.handle_transcript_key(key),
        }
        Vec::new()
    }

    pub fn refresh_file_links(&mut self) {
        let cwd = std::path::PathBuf::from(&self.cwd);
        let mut links: Vec<FileRef> = Vec::new();
        let mut touched: Vec<String> = Vec::new();
        for message in &self.messages {
            for part in &message.parts {
                match part {
                    Part::Text(text) => {
                        for reference in crate::fileopen::detect_in_text(text, &cwd) {
                            if !links.iter().any(|existing| {
                                existing.path == reference.path && existing.line == reference.line
                            }) {
                                links.push(reference);
                            }
                        }
                    }
                    Part::Tool(call) => {
                        for reference in crate::fileopen::detect_in_tool(
                            &call.name,
                            &call.summary,
                            &call.output,
                            &cwd,
                        ) {
                            if !touched.contains(&reference.path) {
                                touched.push(reference.path.clone());
                            }
                            if !links.iter().any(|existing| {
                                existing.path == reference.path && existing.line == reference.line
                            }) {
                                links.push(reference);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        for path in &touched {
            if !self.touched_files.contains(path) {
                self.touched_files.push(path.clone());
            }
        }
        if self.selected_file >= links.len() {
            self.selected_file = links.len().saturating_sub(1);
        }
        if self.touched_selected >= self.touched_files.len() {
            self.touched_selected = self.touched_files.len().saturating_sub(1);
        }
        self.file_links = links;
    }

    fn cycle_selection(&mut self, forward: bool) {
        let sidebar_files =
            self.sidebar_open && self.tab == SideTab::Files && !self.touched_files.is_empty();
        let len = if sidebar_files {
            self.touched_files.len()
        } else {
            self.file_links.len()
        };
        if len == 0 {
            return;
        }
        let current = if sidebar_files {
            self.touched_selected
        } else {
            self.selected_file
        };
        let next = if forward {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        if sidebar_files {
            self.touched_selected = next;
        } else {
            self.selected_file = next;
        }
    }

    fn open_selected_file(&mut self) -> Vec<Effect> {
        if self.sidebar_open && self.tab == SideTab::Files && !self.touched_files.is_empty() {
            if let Some(path) = self.touched_files.get(self.touched_selected).cloned() {
                return vec![Effect::OpenFile { path, line: None }];
            }
        }
        if let Some(reference) = self.file_links.get(self.selected_file).cloned() {
            return vec![Effect::OpenFile {
                path: reference.path,
                line: reference.line,
            }];
        }
        self.messages.push(Message::new(
            Role::System,
            "no file reference selected".to_string(),
        ));
        self.scroll_from_bottom = 0;
        Vec::new()
    }

    fn open_path_command(&mut self, argument: &str) -> Vec<Effect> {
        let raw = argument
            .split_whitespace()
            .next()
            .unwrap_or(argument.trim());
        let cwd = std::path::PathBuf::from(&self.cwd);
        match crate::fileopen::parse_reference(raw, &cwd) {
            Some(reference) => vec![Effect::OpenFile {
                path: reference.path,
                line: reference.line,
            }],
            None => {
                self.messages.push(Message::new(
                    Role::System,
                    format!("file not found in workspace: {raw}"),
                ));
                self.scroll_from_bottom = 0;
                Vec::new()
            }
        }
    }

    pub fn open_workspace_search(&mut self, query: String) -> Vec<Effect> {
        let search = WorkspaceSearch::new(query.trim().to_string(), self.elapsed_ms);
        self.workspace_search = Some(search);
        Vec::new()
    }

    pub fn take_search_request(&mut self) -> Option<SearchRequest> {
        let search = self.workspace_search.as_mut()?;
        if !search.dirty || search.query.trim().is_empty() || self.elapsed_ms < search.due_ms {
            return None;
        }
        search.dirty = false;
        search.loading = true;
        search.seq += 1;
        Some(SearchRequest {
            seq: search.seq,
            cwd: self.cwd.clone(),
            query: search.query.clone(),
            include_glob: search.include_glob.clone(),
            case_sensitive: search.case_sensitive,
            semantic: search.semantic,
            limit: crate::search::MAX_SEARCH_RESULTS,
        })
    }

    fn handle_search_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(search) = self.workspace_search.as_mut() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc => {
                self.workspace_search = None;
                Vec::new()
            }
            KeyCode::Tab => {
                search.focus = match search.focus {
                    SearchFocus::Query => SearchFocus::Glob,
                    SearchFocus::Glob => SearchFocus::Case,
                    SearchFocus::Case => SearchFocus::Mode,
                    SearchFocus::Mode => SearchFocus::Query,
                };
                Vec::new()
            }
            KeyCode::Up => {
                search.selected = search.selected.saturating_sub(1);
                Vec::new()
            }
            KeyCode::Down => {
                if search.selected + 1 < search.matches.len() {
                    search.selected += 1;
                }
                Vec::new()
            }
            KeyCode::Enter => {
                if search.focus == SearchFocus::Mode {
                    search.semantic = !search.semantic;
                    let now = self.elapsed_ms;
                    if let Some(search) = self.workspace_search.as_mut() {
                        search.mark_dirty(now);
                    }
                    return Vec::new();
                }
                if search.focus == SearchFocus::Case {
                    search.case_sensitive = !search.case_sensitive;
                    let now = self.elapsed_ms;
                    if let Some(search) = self.workspace_search.as_mut() {
                        search.mark_dirty(now);
                    }
                    return Vec::new();
                }
                let selected = self
                    .workspace_search
                    .as_ref()
                    .and_then(|search| search.selected_match().cloned());
                if let Some(item) = selected {
                    self.workspace_search = None;
                    return vec![Effect::OpenFile {
                        path: item.path,
                        line: Some(item.line),
                    }];
                }
                Vec::new()
            }
            KeyCode::Char(' ') if search.focus == SearchFocus::Case => {
                search.case_sensitive = !search.case_sensitive;
                let now = self.elapsed_ms;
                if let Some(search) = self.workspace_search.as_mut() {
                    search.mark_dirty(now);
                }
                Vec::new()
            }
            KeyCode::Backspace => {
                let changed = match search.focus {
                    SearchFocus::Query => search.query.pop().is_some(),
                    SearchFocus::Glob => search.include_glob.pop().is_some(),
                    SearchFocus::Case | SearchFocus::Mode => false,
                };
                if changed {
                    let now = self.elapsed_ms;
                    if let Some(search) = self.workspace_search.as_mut() {
                        search.mark_dirty(now);
                    }
                }
                Vec::new()
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                let changed = match search.focus {
                    SearchFocus::Query => {
                        search.query.push(ch);
                        true
                    }
                    SearchFocus::Glob => {
                        search.include_glob.push(ch);
                        true
                    }
                    SearchFocus::Case => {
                        if ch == 'c' || ch == 'C' {
                            search.case_sensitive = !search.case_sensitive;
                            true
                        } else {
                            false
                        }
                    }
                    SearchFocus::Mode => {
                        if ch == 's' || ch == 'S' || ch == ' ' {
                            search.semantic = !search.semantic;
                            true
                        } else {
                            false
                        }
                    }
                };
                if changed {
                    let now = self.elapsed_ms;
                    if let Some(search) = self.workspace_search.as_mut() {
                        search.mark_dirty(now);
                    }
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn handle_transcript_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if self.keymap.matches(Action::OpenFile, &key) || key.code == KeyCode::Enter {
            return self.open_selected_file();
        }
        if self.keymap.matches(Action::ExpandReasoning, &key) {
            self.reasoning_expanded = !self.reasoning_expanded;
            return Vec::new();
        }
        if self.keymap.matches(Action::ExpandTools, &key) {
            self.tools_expanded = !self.tools_expanded;
            return Vec::new();
        }
        if self.keymap.matches(Action::ExpandSubagents, &key) {
            self.subagents_expanded = !self.subagents_expanded;
            return Vec::new();
        }
        if self.keymap.matches(Action::FilesTab, &key) {
            self.tab = SideTab::Files;
            return Vec::new();
        }
        if self.keymap.matches(Action::DiffTab, &key) {
            self.tab = SideTab::Diff;
            return Vec::new();
        }
        if self.keymap.matches(Action::TodoTab, &key) {
            self.tab = SideTab::Todo;
            return Vec::new();
        }
        if self.keymap.matches(Action::UsageTab, &key) {
            self.tab = SideTab::Usage;
            return vec![Effect::RefreshUsage];
        }
        if self.keymap.matches(Action::GitTab, &key) {
            self.tab = SideTab::Git;
            return Vec::new();
        }
        if self.keymap.matches(Action::SessionsTab, &key) {
            self.tab = SideTab::Sessions;
            return Vec::new();
        }
        if self.keymap.matches(Action::JobsTab, &key) {
            self.tab = SideTab::Jobs;
            return vec![Effect::RefreshJobs];
        }
        if self.keymap.matches(Action::MapTab, &key) {
            self.tab = SideTab::Map;
            return vec![Effect::RefreshMap];
        }
        if self.keymap.matches(Action::VisualMode, &key) {
            let total = self.copy_blocks().len();
            if total > 0 {
                self.visual = Some(VisualState {
                    anchor: total - 1,
                    cursor: total - 1,
                });
            }
            return Vec::new();
        }
        if self.keymap.matches(Action::CopyCode, &key) {
            if let Some(code) = self.last_code_block() {
                self.copy_selection(code);
            }
            return Vec::new();
        }
        if self.keymap.matches(Action::Help, &key) {
            self.help_open = true;
            return Vec::new();
        }
        match key.code {
            KeyCode::Up => self.scroll_up(1),
            KeyCode::Down => self.scroll_down(1),
            KeyCode::PageUp => self.scroll_up(10),
            KeyCode::PageDown => self.scroll_down(10),
            KeyCode::Home => self.scroll_up(usize::MAX / 2),
            KeyCode::End => self.follow_tail(),
            KeyCode::Char('g') => self.scroll_up(usize::MAX / 2),
            KeyCode::Char('G') => self.follow_tail(),
            KeyCode::Char('j') => self.scroll_down(1),
            KeyCode::Char('k') => self.scroll_up(1),
            KeyCode::Char('b') => return self.toggle_latest_bookmark(),
            KeyCode::Char('B') => return self.jump_next_bookmark(),
            KeyCode::Char('[') => {
                self.cycle_selection(false);
            }
            KeyCode::Char(']') => {
                self.cycle_selection(true);
            }
            KeyCode::Char('q') => {
                if self.input.is_empty() && !self.is_streaming() {
                    self.quit = true;
                    return vec![Effect::Quit];
                }
            }
            _ => {}
        }
        Vec::new()
    }

    fn handle_onboarding_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut onboarding) = self.onboarding.clone() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc => {
                self.onboarding = None;
                return Vec::new();
            }
            KeyCode::Up | KeyCode::Down => match onboarding.step {
                OnboardingStep::Provider => {
                    let len = onboarding.providers.len();
                    if len > 0 {
                        let delta: isize = if matches!(key.code, KeyCode::Up) {
                            -1
                        } else {
                            1
                        };
                        onboarding.provider_index = (onboarding.provider_index as isize + delta)
                            .clamp(0, len as isize - 1)
                            as usize;
                        let provider = onboarding.providers[onboarding.provider_index].clone();
                        onboarding.models = self.onboarding_models_for(&provider);
                        onboarding.model_index = 0;
                    }
                }
                OnboardingStep::Model => {
                    let len = onboarding.models.len();
                    if len > 0 {
                        let delta: isize = if matches!(key.code, KeyCode::Up) {
                            -1
                        } else {
                            1
                        };
                        onboarding.model_index = (onboarding.model_index as isize + delta)
                            .clamp(0, len as isize - 1)
                            as usize;
                    }
                }
                OnboardingStep::Channel => {
                    let delta: isize = if matches!(key.code, KeyCode::Up) {
                        -1
                    } else {
                        1
                    };
                    onboarding.channel_index = (onboarding.channel_index as isize + delta)
                        .clamp(0, UPDATE_CHANNELS.len() as isize - 1)
                        as usize;
                }
                OnboardingStep::ApiKey => {}
            },
            KeyCode::Backspace => {
                if onboarding.step == OnboardingStep::ApiKey {
                    onboarding.api_key.pop();
                }
            }
            KeyCode::Enter => match onboarding.step {
                OnboardingStep::Provider => {
                    onboarding.step = OnboardingStep::ApiKey;
                }
                OnboardingStep::ApiKey => {
                    if !onboarding.api_key.trim().is_empty() {
                        onboarding.step = OnboardingStep::Model;
                    }
                }
                OnboardingStep::Model => {
                    onboarding.step = OnboardingStep::Channel;
                }
                OnboardingStep::Channel => {
                    let provider = onboarding
                        .providers
                        .get(onboarding.provider_index)
                        .cloned()
                        .unwrap_or_default();
                    let model = onboarding
                        .models
                        .get(onboarding.model_index)
                        .map(|option| option.id.clone())
                        .unwrap_or_else(|| "default".to_string());
                    let api_key = onboarding.api_key.clone();
                    let channel = UPDATE_CHANNELS
                        .get(onboarding.channel_index)
                        .copied()
                        .unwrap_or("stable")
                        .to_string();
                    self.provider = provider.clone();
                    self.model = model.clone();
                    self.onboarding = None;
                    return vec![
                        Effect::SaveProvider {
                            provider,
                            api_key,
                            model,
                        },
                        Effect::SaveChannel { channel },
                    ];
                }
            },
            KeyCode::Char(ch)
                if onboarding.step == OnboardingStep::ApiKey
                    && !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                if onboarding.api_key.chars().count() < 200 {
                    onboarding.api_key.push(ch);
                }
            }
            _ => {}
        }
        self.onboarding = Some(onboarding);
        Vec::new()
    }

    pub fn open_image_overlay(&mut self, attachments: Vec<std::path::PathBuf>) {
        if self.image_protocol == crate::canvas::ImageProtocol::Off {
            self.messages.push(Message::new(
                Role::System,
                "inline images need a kitty or sixel terminal (set TIPPLE_TREE_IMAGE_PROTOCOL=kitty|sixel to override)".to_string(),
            ));
            self.scroll_from_bottom = 0;
            return;
        }
        let Some(path) = attachments.last() else {
            self.messages.push(Message::new(
                Role::System,
                "no image attached — add one with @path.png or Ctrl+V".to_string(),
            ));
            self.scroll_from_bottom = 0;
            return;
        };
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.messages.push(Message::new(
                    Role::System,
                    format!("cannot read {}: {err}", path.display()),
                ));
                self.scroll_from_bottom = 0;
                return;
            }
        };
        match tipple_term::png_dimensions(&bytes) {
            Some((width, height)) => {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("image")
                    .to_string();
                self.image_overlay = Some(ImageOverlay {
                    path: path.display().to_string(),
                    name,
                    width,
                    height,
                    bytes: bytes.len(),
                });
                self.image_placement = None;
            }
            None => {
                self.messages.push(Message::new(
                    Role::System,
                    format!(
                        "only PNG images can be previewed inline ({})",
                        path.display()
                    ),
                ));
                self.scroll_from_bottom = 0;
            }
        }
    }

    pub fn open_theme_picker(&mut self) {
        let names = crate::theme::theme_names();
        if names.is_empty() {
            return;
        }
        let selected = crate::theme::theme_index(&self.theme_name).min(names.len() - 1);
        self.theme_picker = Some(ThemePicker {
            names,
            selected,
            original: self.theme,
            original_name: self.theme_name.clone(),
        });
    }

    fn handle_theme_picker_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut picker) = self.theme_picker.clone() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.theme = picker.original;
                self.theme_name = picker.original_name.clone();
                self.theme_picker = None;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                picker.selected = picker.selected.saturating_sub(1);
                if let Some(name) = picker.names.get(picker.selected).copied() {
                    self.set_theme(name);
                }
                self.theme_picker = Some(picker);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                picker.selected = (picker.selected + 1).min(picker.names.len() - 1);
                if let Some(name) = picker.names.get(picker.selected).copied() {
                    self.set_theme(name);
                }
                self.theme_picker = Some(picker);
            }
            KeyCode::Enter => {
                if let Some(name) = picker.names.get(picker.selected).copied() {
                    self.set_theme(name);
                }
                self.theme_picker = None;
                return vec![Effect::SaveTheme {
                    theme: self.theme_name.clone(),
                }];
            }
            _ => {}
        }
        Vec::new()
    }

    pub fn open_theme_editor(&mut self) {
        let is_builtin = crate::theme::THEMES
            .iter()
            .any(|theme| theme.name == self.theme_name);
        let name = if is_builtin {
            "custom".to_string()
        } else {
            self.theme_name.clone()
        };
        self.theme_editor = Some(ThemeEditor {
            name,
            original_name: self.theme_name.clone(),
            original: self.theme,
            draft: self.theme,
            selected: 0,
            input: None,
            message: None,
            dir: crate::theme::config_themes_dir(),
        });
    }

    fn preview_theme_editor(&mut self, overlay: &ThemeEditor) {
        self.theme = overlay.draft;
        self.theme_name = overlay.name.clone();
    }

    fn close_theme_editor(&mut self, overlay: &ThemeEditor) {
        self.theme = overlay.original;
        self.theme_name = overlay.original_name.clone();
        self.theme_editor = None;
    }

    fn handle_theme_editor_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut overlay) = self.theme_editor.clone() else {
            return Vec::new();
        };
        if let Some(input) = overlay.input.clone() {
            match input {
                ThemeEditorInput::Name(mut buffer) => match key.code {
                    KeyCode::Esc => {
                        overlay.input = None;
                        overlay.message = None;
                    }
                    KeyCode::Backspace => {
                        buffer.pop();
                        overlay.input = Some(ThemeEditorInput::Name(buffer));
                    }
                    KeyCode::Enter => match crate::theme::normalize_theme_name(&buffer) {
                        Ok(name) => {
                            overlay.name = name;
                            overlay.input = None;
                            overlay.message = Some(format!("theme name set to {}", overlay.name));
                        }
                        Err(err) => {
                            overlay.input = Some(ThemeEditorInput::Name(buffer));
                            overlay.message = Some(err);
                        }
                    },
                    KeyCode::Char(ch)
                        if !key.modifiers.contains(KeyModifiers::CONTROL)
                            && !key.modifiers.contains(KeyModifiers::ALT) =>
                    {
                        buffer.push(ch);
                        overlay.input = Some(ThemeEditorInput::Name(buffer));
                    }
                    _ => {}
                },
                ThemeEditorInput::Hex(mut buffer) => match key.code {
                    KeyCode::Esc => {
                        overlay.input = None;
                        overlay.message = None;
                    }
                    KeyCode::Backspace => {
                        buffer.pop();
                        overlay.input = Some(ThemeEditorInput::Hex(buffer));
                    }
                    KeyCode::Enter => {
                        if let Some(color) = crate::theme::parse_hex(&buffer) {
                            crate::theme::set_token_color(
                                &mut overlay.draft,
                                overlay.selected,
                                color,
                            );
                            overlay.input = None;
                            overlay.message = None;
                        } else {
                            overlay.message = Some(format!("not a hex colour: {buffer:?}"));
                            overlay.input = Some(ThemeEditorInput::Hex(buffer));
                        }
                    }
                    KeyCode::Char(ch) if ch.is_ascii_hexdigit() || ch == '#' => {
                        buffer.push(ch);
                        overlay.input = Some(ThemeEditorInput::Hex(buffer));
                    }
                    _ => {}
                },
            }
            self.preview_theme_editor(&overlay);
            self.theme_editor = Some(overlay);
            return Vec::new();
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.close_theme_editor(&overlay);
                return Vec::new();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                overlay.selected = overlay.selected.saturating_sub(1);
                overlay.message = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let last = crate::theme::TOKEN_NAMES.len() - 1;
                overlay.selected = (overlay.selected + 1).min(last);
                overlay.message = None;
            }
            KeyCode::Left | KeyCode::Char('h') => {
                crate::theme::adjust_token(&mut overlay.draft, overlay.selected, -12);
                overlay.message = None;
            }
            KeyCode::Right | KeyCode::Char('l') => {
                crate::theme::adjust_token(&mut overlay.draft, overlay.selected, 12);
                overlay.message = None;
            }
            KeyCode::Enter => {
                let last = crate::theme::TOKEN_NAMES.len() - 1;
                let index = overlay.selected.min(last);
                let token = crate::theme::TOKEN_NAMES[index];
                overlay.input = Some(ThemeEditorInput::Hex(String::new()));
                overlay.message = Some(format!("type a hex colour for {token}"));
            }
            KeyCode::Char('n') => {
                overlay.input = Some(ThemeEditorInput::Name(overlay.name.clone()));
                overlay.message = Some("type a theme name".to_string());
            }
            KeyCode::Char('r') => {
                overlay.draft = overlay.original;
                overlay.message = Some("reverted edits".to_string());
            }
            KeyCode::Char('s') => {
                match crate::theme::save_theme_file(&overlay.dir, &overlay.name, &overlay.draft) {
                    Ok(path) => {
                        crate::theme::reload_catalog();
                        let name = overlay.name.clone();
                        self.theme_editor = None;
                        self.set_theme(&name);
                        self.info = Some(format!("saved theme {name} to {}", path.display()));
                        return vec![Effect::SaveTheme { theme: name }];
                    }
                    Err(err) => {
                        overlay.message = Some(err);
                    }
                }
            }
            _ => {}
        }
        self.preview_theme_editor(&overlay);
        self.theme_editor = Some(overlay);
        Vec::new()
    }

    fn handle_permissions_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut overlay) = self.permissions_overlay.clone() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.permissions_overlay = None;
                return Vec::new();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                overlay.selected = overlay.selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if overlay.selected + 1 < self.permissions.len() {
                    overlay.selected += 1;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Char('t') => {
                if let Some(entry) = self.permissions.get(overlay.selected).cloned() {
                    self.permissions_overlay = Some(overlay);
                    return vec![Effect::TogglePermission(entry)];
                }
                overlay.message = Some("no permission rule selected".to_string());
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if let Some(entry) = self.permissions.get(overlay.selected).cloned() {
                    if entry.source == "session" {
                        self.permissions_overlay = Some(overlay);
                        return vec![Effect::RemoveSessionGrant(entry)];
                    }
                    overlay.message = Some("only session grants can be removed".to_string());
                } else {
                    overlay.message = Some("no permission rule selected".to_string());
                }
            }
            KeyCode::Char('r') => {
                self.permissions_overlay = Some(overlay);
                return vec![Effect::RefreshPermissions];
            }
            _ => {}
        }
        self.permissions_overlay = Some(overlay);
        Vec::new()
    }

    fn handle_memory_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut overlay) = self.memory_overlay.clone() else {
            return Vec::new();
        };
        if let Some(mut buffer) = overlay.adding.clone() {
            match key.code {
                KeyCode::Esc => {
                    overlay.adding = None;
                }
                KeyCode::Backspace => {
                    buffer.pop();
                    overlay.adding = Some(buffer);
                }
                KeyCode::Tab => {
                    overlay.add_scope = match overlay.add_scope {
                        tipple_config::MemoryScope::Project => tipple_config::MemoryScope::Global,
                        tipple_config::MemoryScope::Global => tipple_config::MemoryScope::Project,
                    };
                }
                KeyCode::Enter => {
                    match crate::memory::add_entry(&self.cwd, overlay.add_scope, &buffer) {
                        Ok(_) => {
                            self.memory_entries = crate::memory::load_entries(&self.cwd);
                            overlay.selected = self.memory_entries.len().saturating_sub(1);
                            overlay.message =
                                Some(format!("added to {} memory", overlay.add_scope.as_str()));
                            overlay.adding = None;
                        }
                        Err(err) => {
                            overlay.message = Some(err);
                        }
                    }
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    buffer.push(ch);
                    overlay.adding = Some(buffer);
                }
                _ => {}
            }
            self.memory_overlay = Some(overlay);
            return Vec::new();
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.memory_overlay = None;
                return Vec::new();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                overlay.selected = overlay.selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if overlay.selected + 1 < self.memory_entries.len() {
                    overlay.selected += 1;
                }
            }
            KeyCode::Char('a') => {
                overlay.adding = Some(String::new());
                overlay.message = None;
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if let Some(entry) = self.memory_entries.get(overlay.selected).cloned() {
                    match crate::memory::remove_entry(&self.cwd, &entry) {
                        Ok(_) => {
                            self.memory_entries = crate::memory::load_entries(&self.cwd);
                            overlay.selected = overlay
                                .selected
                                .min(self.memory_entries.len().saturating_sub(1));
                            overlay.message = Some("removed memory entry".to_string());
                        }
                        Err(err) => {
                            overlay.message = Some(err);
                        }
                    }
                } else {
                    overlay.message = Some("no memory entry selected".to_string());
                }
            }
            _ => {}
        }
        self.memory_overlay = Some(overlay);
        Vec::new()
    }

    fn handle_settings_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char(',') => {
                self.settings_open = false;
            }
            KeyCode::Up => {
                self.settings_selected = self.settings_selected.saturating_sub(1);
            }
            KeyCode::Down => {
                self.settings_selected = (self.settings_selected + 1).min(10);
            }
            KeyCode::Left | KeyCode::Right => {
                if self.settings_selected == 0 {
                    return self.cycle_theme(if matches!(key.code, KeyCode::Left) {
                        -1
                    } else {
                        1
                    });
                }
                if self.settings_selected == 1 {
                    self.mouse_enabled = !self.mouse_enabled;
                    self.prefs_dirty = true;
                } else if self.settings_selected == 2 {
                    self.reduced_motion = !self.reduced_motion;
                    self.prefs_dirty = true;
                } else if self.settings_selected == 3 {
                    self.wrap = !self.wrap;
                    self.prefs_dirty = true;
                } else if self.settings_selected == 4 {
                    self.notify = !self.notify;
                    self.prefs_dirty = true;
                } else if self.settings_selected == 5 {
                    self.notify_sound = !self.notify_sound;
                    self.prefs_dirty = true;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => match self.settings_selected {
                0 => return self.cycle_theme(1),
                1 => {
                    self.mouse_enabled = !self.mouse_enabled;
                    self.prefs_dirty = true;
                }
                2 => {
                    self.reduced_motion = !self.reduced_motion;
                    self.prefs_dirty = true;
                }
                3 => {
                    self.wrap = !self.wrap;
                    self.prefs_dirty = true;
                }
                4 => {
                    self.notify = !self.notify;
                    self.prefs_dirty = true;
                }
                5 => {
                    self.notify_sound = !self.notify_sound;
                    self.prefs_dirty = true;
                }
                6..=8 => {}
                9 => {
                    self.settings_open = false;
                    return self.execute_command("/memory");
                }
                _ => self.settings_open = false,
            },
            _ => {}
        }
        Vec::new()
    }

    fn cycle_theme(&mut self, delta: i32) -> Vec<Effect> {
        let current = theme_index(&self.theme_name) as i32;
        let len = theme_count() as i32;
        let next = ((current + delta) % len + len) % len;
        let name = theme_name_at(next as usize).to_string();
        self.set_theme(&name);
        vec![Effect::SaveTheme {
            theme: self.theme_name.clone(),
        }]
    }

    fn handle_find_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut find) = self.find.clone() else {
            return Vec::new();
        };
        if find.active {
            match key.code {
                KeyCode::Esc => {
                    self.find = None;
                    self.find_matches.clear();
                    return Vec::new();
                }
                KeyCode::Enter => {
                    if find.query.is_empty() {
                        self.find = None;
                        self.find_matches.clear();
                    } else {
                        find.active = false;
                        self.find = Some(find);
                    }
                    return Vec::new();
                }
                KeyCode::Backspace => {
                    find.query.pop();
                    find.index = 0;
                    self.find = Some(find);
                    return Vec::new();
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    find.query.push(ch);
                    find.index = 0;
                    self.find = Some(find);
                    return Vec::new();
                }
                _ => {
                    self.find = Some(find);
                    return Vec::new();
                }
            }
        }
        match key.code {
            KeyCode::Esc => {
                self.find = None;
                self.find_matches.clear();
            }
            KeyCode::Down | KeyCode::Char('n') => {
                if !self.find_matches.is_empty() {
                    find.index = (find.index + 1) % self.find_matches.len();
                }
                self.find = Some(find);
            }
            KeyCode::Up | KeyCode::Char('N') => {
                if !self.find_matches.is_empty() {
                    let len = self.find_matches.len();
                    find.index = (find.index + len - 1) % len;
                }
                self.find = Some(find);
            }
            KeyCode::Char('/') | KeyCode::Backspace => {
                find.active = true;
                if matches!(key.code, KeyCode::Backspace) {
                    find.query.pop();
                }
                self.find = Some(find);
            }
            _ => {}
        }
        Vec::new()
    }

    fn handle_visual_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut visual) = self.visual.clone() else {
            return Vec::new();
        };
        let total = self.copy_blocks().len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.visual = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if total > 0 {
                    visual.cursor = (visual.cursor + 1).min(total - 1);
                    self.visual = Some(visual);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                visual.cursor = visual.cursor.saturating_sub(1);
                self.visual = Some(visual);
            }
            KeyCode::Enter | KeyCode::Char('y') => {
                if let Some(text) = self.visual_text() {
                    self.copy_selection(text);
                }
                self.visual = None;
            }
            KeyCode::Char('e') => {
                let text = self.visual_text();
                self.visual = None;
                if let Some(text) = text {
                    return self.explain_text(&text);
                }
            }
            KeyCode::Char('b') => {
                if let Some((low, _)) = self.visual_range() {
                    let blocks = self.copy_blocks();
                    if let Some(block) = blocks.get(low) {
                        let index = block.message_index;
                        self.visual = None;
                        return self.toggle_bookmark(index);
                    }
                }
            }
            KeyCode::Char('f') => {
                let blocks = self.copy_blocks();
                if let Some(block) = blocks.get(visual.cursor) {
                    let message_index = block.message_index;
                    if let Some(message) = self.messages.get(message_index) {
                        let from_user = message.role == Role::User;
                        let user_messages = self.messages[..=message_index]
                            .iter()
                            .filter(|message| message.role == Role::User)
                            .count();
                        self.visual = None;
                        if !self.session_id.trim().is_empty() && user_messages > 0 {
                            self.open_new_tab();
                            return vec![Effect::ForkSessionAt {
                                user_messages,
                                from_user,
                                label: None,
                            }];
                        }
                    }
                }
            }
            _ => {}
        }
        Vec::new()
    }

    fn handle_second_opinion_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(prompt) = self.second_opinion.clone() else {
            return Vec::new();
        };
        if prompt.editing {
            match key.code {
                KeyCode::Esc => {
                    if let Some(prompt) = self.second_opinion.as_mut() {
                        prompt.editing = false;
                        prompt.reason.clear();
                    }
                }
                KeyCode::Enter => {
                    let reason = prompt.reason.trim().to_string();
                    if !reason.is_empty() {
                        self.second_opinion = None;
                        return vec![Effect::ResolveSecondOpinion {
                            request_id: prompt.request_id,
                            override_reason: Some(reason),
                        }];
                    }
                }
                KeyCode::Backspace => {
                    if let Some(prompt) = self.second_opinion.as_mut() {
                        prompt.reason.pop();
                    }
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    if let Some(prompt) = self.second_opinion.as_mut() {
                        prompt.reason.push(ch);
                    }
                }
                _ => {}
            }
            return Vec::new();
        }
        match key.code {
            KeyCode::Char('o') | KeyCode::Char('O') => {
                if let Some(prompt) = self.second_opinion.as_mut() {
                    prompt.editing = true;
                    prompt.reason.clear();
                }
                Vec::new()
            }
            KeyCode::Char('a') | KeyCode::Char('A') | KeyCode::Enter => {
                self.second_opinion = None;
                vec![Effect::ResolveSecondOpinion {
                    request_id: prompt.request_id,
                    override_reason: None,
                }]
            }
            _ => Vec::new(),
        }
    }

    fn handle_diff_review_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(review) = self.diff_review.as_mut() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                self.diff_review = None;
                return Vec::new();
            }
            KeyCode::Up | KeyCode::Char('k') => review.move_prev(),
            KeyCode::Down | KeyCode::Char('j') => review.move_next(),
            KeyCode::Char('a') => review.set_verdict(crate::diff_review::HunkVerdict::Accept),
            KeyCode::Char('A') => review.set_all(crate::diff_review::HunkVerdict::Accept),
            KeyCode::Char('r') => review.set_verdict(crate::diff_review::HunkVerdict::Revert),
            KeyCode::Char('R') => review.set_all(crate::diff_review::HunkVerdict::Revert),
            KeyCode::Enter => {
                let targets = review.revert_targets();
                self.diff_review = None;
                if targets.is_empty() {
                    self.info = Some("kept every hunk".to_string());
                    return Vec::new();
                }
                let cwd = std::path::PathBuf::from(&self.cwd);
                let mut reverted = 0usize;
                for (path, index) in targets {
                    let action = crate::git_panel::GitAction::RevertHunk { path, hunk: index };
                    match crate::git_panel::execute_git_action(&cwd, &action) {
                        Ok(_) => reverted += 1,
                        Err(err) => {
                            self.info = Some(format!("revert failed: {err}"));
                            return vec![Effect::RefreshWorkspace];
                        }
                    }
                }
                self.info = Some(format!(
                    "reverted {reverted} hunk{}",
                    if reverted == 1 { "" } else { "s" }
                ));
                return vec![Effect::RefreshWorkspace];
            }
            _ => {}
        }
        Vec::new()
    }

    fn handle_review_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(prompt) = self.review.clone() else {
            return Vec::new();
        };
        if let Some(buffer) = prompt.editing.clone() {
            let mut buffer = buffer;
            match key.code {
                KeyCode::Esc => {
                    if let Some(review) = self.review.as_mut() {
                        review.editing = None;
                    }
                }
                KeyCode::Enter => {
                    if let Some(review) = self.review.as_mut() {
                        if let Some(slot) = review.choices.get_mut(review.selected) {
                            *slot = Some(tipple_tools::HunkChoice::Edit(buffer));
                        }
                        let next = review.selected + 1;
                        review.selected = next.min(review.change.hunks.len().saturating_sub(1));
                        review.editing = None;
                    }
                }
                KeyCode::Backspace => {
                    buffer.pop();
                    if let Some(review) = self.review.as_mut() {
                        review.editing = Some(buffer);
                    }
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    buffer.push(ch);
                    if let Some(review) = self.review.as_mut() {
                        review.editing = Some(buffer);
                    }
                }
                _ => {}
            }
            return Vec::new();
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(review) = self.review.as_mut() {
                    review.selected = review.selected.saturating_sub(1);
                }
                Vec::new()
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(review) = self.review.as_mut() {
                    let max = review.change.hunks.len().saturating_sub(1);
                    review.selected = (review.selected + 1).min(max);
                }
                Vec::new()
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                if let Some(review) = self.review.as_mut() {
                    if let Some(slot) = review.choices.get_mut(review.selected) {
                        *slot = Some(tipple_tools::HunkChoice::Approve);
                    }
                    if matches!(key.code, KeyCode::Char('A')) {
                        for slot in review.choices.iter_mut() {
                            *slot = Some(tipple_tools::HunkChoice::Approve);
                        }
                    } else {
                        let next = review.selected + 1;
                        review.selected = next.min(review.change.hunks.len().saturating_sub(1));
                    }
                }
                Vec::new()
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                if let Some(review) = self.review.as_mut() {
                    if let Some(slot) = review.choices.get_mut(review.selected) {
                        *slot = Some(tipple_tools::HunkChoice::Reject);
                    }
                    if matches!(key.code, KeyCode::Char('R')) {
                        for slot in review.choices.iter_mut() {
                            *slot = Some(tipple_tools::HunkChoice::Reject);
                        }
                    } else {
                        let next = review.selected + 1;
                        review.selected = next.min(review.change.hunks.len().saturating_sub(1));
                    }
                }
                Vec::new()
            }
            KeyCode::Char('e') | KeyCode::Char('E') => {
                if let Some(review) = self.review.as_mut() {
                    let initial = review
                        .change
                        .hunks
                        .get(review.selected)
                        .map(|hunk| hunk.new_lines.join("\n"))
                        .unwrap_or_default();
                    review.editing = Some(initial);
                }
                Vec::new()
            }
            KeyCode::Enter | KeyCode::Char('s') | KeyCode::Char('S') => {
                let response = prompt.response(true);
                self.review = None;
                vec![Effect::ResolveReview {
                    request_id: prompt.request_id,
                    response,
                }]
            }
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                let response = prompt.response(false);
                self.review = None;
                vec![Effect::ResolveReview {
                    request_id: prompt.request_id,
                    response,
                }]
            }
            _ => Vec::new(),
        }
    }

    fn handle_approval_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(prompt) = self.approval.clone() else {
            return Vec::new();
        };
        let decision = match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => ApprovalDecision::AllowOnce,
            KeyCode::Char('a') | KeyCode::Char('A') => ApprovalDecision::AlwaysAllow,
            KeyCode::Char('d')
            | KeyCode::Char('D')
            | KeyCode::Char('n')
            | KeyCode::Char('N')
            | KeyCode::Enter
            | KeyCode::Esc => ApprovalDecision::Deny,
            _ => return Vec::new(),
        };
        self.approval = self.approval_queue.first().cloned();
        if self.approval.is_some() {
            self.approval_queue.remove(0);
        }
        vec![Effect::Approve {
            request_id: prompt.request_id,
            decision,
        }]
    }

    fn handle_session_picker_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let total = self.sessions.len() + 1;
        let selected = self.session_picker_index();
        if let Some(mut buffer) = self.session_import.clone() {
            match key.code {
                KeyCode::Esc => self.session_import = None,
                KeyCode::Backspace => {
                    buffer.pop();
                    self.session_import = Some(buffer);
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    buffer.push(ch);
                    self.session_import = Some(buffer);
                }
                KeyCode::Enter => {
                    self.session_import = None;
                    let path = buffer.trim().to_string();
                    if path.is_empty() {
                        return Vec::new();
                    }
                    return vec![Effect::ImportSession(path)];
                }
                _ => {}
            }
            return Vec::new();
        }
        if !self.session_search.is_empty() {
            match key.code {
                KeyCode::Esc => {
                    self.session_search.clear();
                    self.session_search_results.clear();
                    if let Some(picker) = self.session_picker.as_mut() {
                        picker.selected = 0;
                    }
                }
                KeyCode::Backspace => {
                    self.session_search.pop();
                    if let Some(picker) = self.session_picker.as_mut() {
                        picker.selected = 0;
                    }
                    return vec![Effect::SearchSessions(self.session_search.clone())];
                }
                KeyCode::Up => {
                    if let Some(picker) = self.session_picker.as_mut() {
                        picker.selected = picker.selected.saturating_sub(1);
                    }
                }
                KeyCode::Down => {
                    let len = self.session_search_results.len();
                    if let Some(picker) = self.session_picker.as_mut() {
                        if picker.selected + 1 < len {
                            picker.selected += 1;
                        }
                    }
                }
                KeyCode::Enter => {
                    if let Some(entry) = self.session_search_results.get(selected).cloned() {
                        self.session_picker = None;
                        self.session_search.clear();
                        self.session_search_results.clear();
                        return vec![Effect::ResumeSessionAt {
                            id: entry.session_id,
                            message_index: entry.message_index,
                        }];
                    }
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    self.session_search.push(ch);
                    if let Some(picker) = self.session_picker.as_mut() {
                        picker.selected = 0;
                    }
                    return vec![Effect::SearchSessions(self.session_search.clone())];
                }
                _ => {}
            }
            return Vec::new();
        }
        if let Some(mut buffer) = self.session_tagging.clone() {
            match key.code {
                KeyCode::Esc => self.session_tagging = None,
                KeyCode::Backspace => {
                    buffer.pop();
                    self.session_tagging = Some(buffer);
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    if buffer.chars().count() < 120 {
                        buffer.push(ch);
                    }
                    self.session_tagging = Some(buffer);
                }
                KeyCode::Enter => {
                    self.session_tagging = None;
                    if selected == 0 {
                        return Vec::new();
                    }
                    let tags: Vec<String> = buffer
                        .split(|ch: char| ch == ',' || ch.is_whitespace())
                        .map(|tag| tag.trim().trim_start_matches('#').to_string())
                        .filter(|tag| !tag.is_empty())
                        .collect();
                    if let Some(entry) = self.sessions.get_mut(selected - 1) {
                        entry.tags = tags.clone();
                        return vec![Effect::SetSessionTags {
                            id: entry.id.clone(),
                            tags,
                        }];
                    }
                }
                _ => {}
            }
            return Vec::new();
        }
        if let Some(mut buffer) = self.session_folder_edit.clone() {
            match key.code {
                KeyCode::Esc => self.session_folder_edit = None,
                KeyCode::Backspace => {
                    buffer.pop();
                    self.session_folder_edit = Some(buffer);
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    if buffer.chars().count() < 80 {
                        buffer.push(ch);
                    }
                    self.session_folder_edit = Some(buffer);
                }
                KeyCode::Enter => {
                    self.session_folder_edit = None;
                    if selected == 0 {
                        return Vec::new();
                    }
                    let folder = buffer.trim().to_string();
                    let folder = if folder.is_empty() {
                        None
                    } else {
                        Some(folder)
                    };
                    if let Some(entry) = self.sessions.get_mut(selected - 1) {
                        entry.folder = folder.clone();
                        return vec![Effect::SetSessionFolder {
                            id: entry.id.clone(),
                            folder,
                        }];
                    }
                }
                _ => {}
            }
            return Vec::new();
        }
        if let Some(mut buffer) = self.session_rename.clone() {
            match key.code {
                KeyCode::Esc => {
                    self.session_rename = None;
                }
                KeyCode::Backspace => {
                    buffer.pop();
                    self.session_rename = Some(buffer);
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    if buffer.chars().count() < 80 {
                        buffer.push(ch);
                    }
                    self.session_rename = Some(buffer);
                }
                KeyCode::Enter => {
                    self.session_rename = None;
                    let title = buffer.trim().to_string();
                    if title.is_empty() || selected == 0 {
                        return Vec::new();
                    }
                    if let Some(entry) = self.sessions.get_mut(selected - 1) {
                        entry.title = Some(title.clone());
                        return vec![Effect::RenameSession {
                            id: entry.id.clone(),
                            title,
                        }];
                    }
                }
                _ => {}
            }
            return Vec::new();
        }
        let confirm = self
            .session_picker
            .as_ref()
            .map(|picker| picker.confirm_delete)
            .unwrap_or(false);
        if confirm {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    if let Some(picker) = self.session_picker.as_mut() {
                        picker.confirm_delete = false;
                    }
                    if let Some(entry) = self.sessions.get(selected.saturating_sub(1)) {
                        return vec![Effect::DeleteSession(entry.id.clone())];
                    }
                }
                _ => {
                    if let Some(picker) = self.session_picker.as_mut() {
                        picker.confirm_delete = false;
                    }
                }
            }
            return Vec::new();
        }
        match key.code {
            KeyCode::Esc => {
                self.session_picker = None;
                self.session_rename = None;
                self.session_tagging = None;
                self.session_folder_edit = None;
                self.session_search.clear();
                self.session_search_results.clear();
                self.session_import = None;
            }
            KeyCode::Char('p') => {
                if selected > 0 {
                    if let Some(entry) = self.sessions.get_mut(selected - 1) {
                        entry.pinned = !entry.pinned;
                        let pinned = entry.pinned;
                        self.info = Some(if pinned {
                            format!("pinned session {}", entry.id)
                        } else {
                            format!("unpinned session {}", entry.id)
                        });
                        return vec![Effect::SetSessionPinned {
                            id: entry.id.clone(),
                            pinned,
                        }];
                    }
                }
            }
            KeyCode::Char('t') => {
                if selected > 0 {
                    if let Some(entry) = self.sessions.get(selected - 1) {
                        self.session_tagging = Some(entry.tags.join(" "));
                    }
                }
            }
            KeyCode::Char('f') => {
                if selected > 0 {
                    if let Some(entry) = self.sessions.get(selected - 1) {
                        self.session_folder_edit = Some(entry.folder.clone().unwrap_or_default());
                    }
                }
            }
            KeyCode::Char('e') => {
                if selected > 0 {
                    if let Some(entry) = self.sessions.get(selected - 1) {
                        return vec![Effect::ExportSession(entry.id.clone())];
                    }
                }
            }
            KeyCode::Char('i') => {
                self.session_import = Some(String::new());
            }
            KeyCode::Char('r') => {
                if selected > 0 {
                    let existing = self
                        .sessions
                        .get(selected - 1)
                        .and_then(|entry| entry.title.clone())
                        .unwrap_or_default();
                    self.session_rename = Some(existing);
                }
            }
            KeyCode::Up => {
                if let Some(picker) = self.session_picker.as_mut() {
                    picker.selected = selected.saturating_sub(1);
                }
            }
            KeyCode::Down => {
                if let Some(picker) = self.session_picker.as_mut() {
                    picker.selected = (selected + 1).min(total.saturating_sub(1));
                }
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if selected > 0 {
                    if let Some(picker) = self.session_picker.as_mut() {
                        picker.confirm_delete = true;
                    }
                }
            }
            KeyCode::Char('n') => {
                self.session_picker = None;
                return vec![Effect::NewSession];
            }
            KeyCode::Enter => {
                self.session_picker = None;
                if selected == 0 {
                    return vec![Effect::NewSession];
                }
                if let Some(entry) = self.sessions.get(selected - 1) {
                    return vec![Effect::ResumeSession(entry.id.clone())];
                }
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.session_search.push(ch);
                if let Some(picker) = self.session_picker.as_mut() {
                    picker.selected = 0;
                }
                return vec![Effect::SearchSessions(self.session_search.clone())];
            }
            _ => {}
        }
        Vec::new()
    }

    fn handle_checkpoints_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(mut overlay) = self.checkpoints_overlay.take() else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Vec::new(),
            KeyCode::Up | KeyCode::Char('k') => {
                overlay.selected = overlay.selected.saturating_sub(1);
                self.checkpoints_overlay = Some(overlay);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if overlay.selected + 1 < overlay.entries.len() {
                    overlay.selected += 1;
                }
                self.checkpoints_overlay = Some(overlay);
            }
            KeyCode::Enter => {
                if let Some(entry) = overlay.entries.get(overlay.selected) {
                    return vec![Effect::RevertToCheckpoint(entry.id)];
                }
            }
            _ => {
                self.checkpoints_overlay = Some(overlay);
            }
        }
        Vec::new()
    }

    fn handle_mention_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let matches = self.mention_matches();
        match key.code {
            KeyCode::Esc => {
                self.mention = None;
                return Vec::new();
            }
            KeyCode::Up => {
                let index = self.mention_index();
                if let Some(mention) = self.mention.as_mut() {
                    mention.selected = index.saturating_sub(1);
                }
                return Vec::new();
            }
            KeyCode::Down => {
                let index = self.mention_index();
                if index + 1 < matches.len() {
                    if let Some(mention) = self.mention.as_mut() {
                        mention.selected = index + 1;
                    }
                }
                return Vec::new();
            }
            KeyCode::Tab | KeyCode::Enter => {
                if !matches.is_empty() {
                    self.accept_mention();
                    return Vec::new();
                }
                self.mention = None;
                if key.code == KeyCode::Tab {
                    return Vec::new();
                }
            }
            KeyCode::Backspace => {
                self.backspace();
                self.refresh_mention();
                return Vec::new();
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.insert_char(ch);
                self.refresh_mention();
                return Vec::new();
            }
            _ => {}
        }
        let effects = self.handle_composer_key(key);
        self.refresh_mention();
        effects
    }

    fn handle_palette_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let matches = self.palette_matches();
        match key.code {
            KeyCode::Esc => {
                self.input.clear();
                self.cursor = 0;
                self.palette_selected = 0;
            }
            KeyCode::Up => {
                let index = self.palette_index();
                self.palette_selected = index.saturating_sub(1);
            }
            KeyCode::Down => {
                let index = self.palette_index();
                if index + 1 < matches.len() {
                    self.palette_selected = index + 1;
                }
            }
            KeyCode::Tab => {
                if let Some((name, _)) = matches.get(self.palette_index()) {
                    self.set_input(name);
                }
            }
            KeyCode::Enter => {
                if let Some((name, _)) = matches.get(self.palette_index()) {
                    let input = self.input.trim().to_string();
                    let command_line = if input
                        .split_once(char::is_whitespace)
                        .map(|(_, args)| !args.trim().is_empty())
                        .unwrap_or(false)
                    {
                        input
                    } else {
                        name.clone()
                    };
                    if is_builtin_command(name) {
                        return self.execute_command(&command_line);
                    }
                    self.input.clear();
                    self.cursor = 0;
                    self.palette_selected = 0;
                    return vec![Effect::SubmitTemplate(command_line)];
                }
                let input = self.input.trim().to_string();
                if input
                    .split_once(char::is_whitespace)
                    .map(|(_, args)| !args.trim().is_empty())
                    .unwrap_or(false)
                {
                    self.input.clear();
                    self.cursor = 0;
                    self.palette_selected = 0;
                    return vec![Effect::SubmitTemplate(input)];
                }
                if let Some(name) = input.strip_prefix('/') {
                    let name = name.trim().to_string();
                    self.input.clear();
                    self.cursor = 0;
                    self.palette_selected = 0;
                    if !name.is_empty() {
                        self.messages.push(Message::new(
                            Role::System,
                            format!("unknown command /{name} (try /help)"),
                        ));
                        self.scroll_from_bottom = 0;
                    }
                }
            }
            KeyCode::Backspace => self.backspace(),
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.insert_char(ch);
                self.palette_selected = 0;
            }
            _ => {}
        }
        Vec::new()
    }

    fn handle_picker_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        match key.code {
            KeyCode::Esc => self.model_picker = None,
            KeyCode::Up => {
                let index = self.picker_index();
                if let Some(picker) = self.model_picker.as_mut() {
                    picker.selected = index.saturating_sub(1);
                }
            }
            KeyCode::Down => {
                let index = self.picker_index();
                let len = self.filtered_models().len();
                if index + 1 < len {
                    if let Some(picker) = self.model_picker.as_mut() {
                        picker.selected = index + 1;
                    }
                }
            }
            KeyCode::Enter => {
                let index = self.picker_index();
                let chosen = self
                    .filtered_models()
                    .get(index)
                    .map(|model| (model.provider.clone(), model.id.clone()));
                if let Some((provider, id)) = chosen {
                    self.provider = provider.clone();
                    self.model = id.clone();
                    self.model_picker = None;
                    return vec![Effect::SwitchModel {
                        provider,
                        model: id,
                    }];
                }
            }
            KeyCode::Backspace => {
                if let Some(picker) = self.model_picker.as_mut() {
                    picker.filter.pop();
                    picker.selected = 0;
                }
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                if let Some(picker) = self.model_picker.as_mut() {
                    picker.filter.push(ch);
                    picker.selected = 0;
                }
            }
            _ => {}
        }
        Vec::new()
    }

    fn execute_command(&mut self, input: &str) -> Vec<Effect> {
        let input = input.trim();
        let (command, argument) = match input.split_once(char::is_whitespace) {
            Some((name, rest)) => (name, rest.trim()),
            None => (input, ""),
        };
        let attachments =
            crate::mentions::image_attachment_paths(&self.input, std::path::Path::new(&self.cwd));
        self.input.clear();
        self.cursor = 0;
        self.palette_selected = 0;
        match command {
            "/agent" => {
                return self.set_agent_from_command(argument);
            }
            "/usage" => {
                self.tab = SideTab::Usage;
                self.sidebar_open = true;
                return vec![Effect::RefreshUsage];
            }
            "/cwd" => {
                if argument.is_empty() {
                    if self.workspace_recents.is_empty() {
                        self.workspace_recents = crate::workspaces::load_recents();
                    }
                    let picker =
                        crate::workspaces::open_picker(&self.cwd, self.workspace_recents.clone());
                    self.workspace_picker = Some(picker);
                    return Vec::new();
                }
                return self.change_workspace(argument);
            }
            "/memory" => {
                self.memory_entries = crate::memory::load_entries(&self.cwd);
                self.memory_overlay = Some(MemoryOverlay {
                    selected: 0,
                    adding: None,
                    add_scope: tipple_config::MemoryScope::Project,
                    message: None,
                });
                return Vec::new();
            }
            "/permissions" => {
                self.permissions_overlay = Some(PermissionsOverlay {
                    selected: 0,
                    message: None,
                });
                return vec![Effect::RefreshPermissions];
            }
            "/compact" => {
                let trimmed = argument.trim();
                if trimmed.eq_ignore_ascii_case("preview") {
                    return vec![Effect::CompactPreview];
                }
                if !trimmed.is_empty() {
                    return vec![Effect::CompactWithSummary(trimmed.to_string())];
                }
                return vec![Effect::Compact];
            }
            "/diff" => {
                self.tab = SideTab::Diff;
                self.sidebar_open = true;
                return vec![Effect::RefreshWorkspace];
            }
            "/diff-review" => {
                let cwd = std::path::PathBuf::from(&self.cwd);
                let hunks = crate::diff_review::collect_hunks(&cwd, &self.touched_files);
                match crate::diff_review::DiffReview::new(hunks) {
                    Some(review) => self.diff_review = Some(review),
                    None => self.info = Some("no hunks to review".to_string()),
                }
                return Vec::new();
            }
            "/git" => {
                self.tab = SideTab::Git;
                self.sidebar_open = true;
                return vec![Effect::GitCommand(argument.to_string())];
            }
            "/stack" => {
                self.tab = SideTab::Git;
                self.sidebar_open = true;
                return vec![Effect::GitWorkflowCommand(format!(
                    "stack {}",
                    argument.trim()
                ))];
            }
            "/cherry-pick" => {
                self.tab = SideTab::Git;
                self.sidebar_open = true;
                return vec![Effect::GitWorkflowCommand(format!(
                    "cherry-pick {}",
                    argument.trim()
                ))];
            }
            "/bisect" => {
                self.tab = SideTab::Git;
                self.sidebar_open = true;
                return vec![Effect::GitWorkflowCommand(format!(
                    "bisect {}",
                    argument.trim()
                ))];
            }
            "/pr" => {
                let parts: Vec<&str> = argument.split_whitespace().collect();
                if parts
                    .first()
                    .map(|word| word.eq_ignore_ascii_case("review"))
                    .unwrap_or(false)
                {
                    let number = parts
                        .get(1)
                        .and_then(|value| value.trim_start_matches('#').parse::<u64>().ok());
                    let Some(number) = number else {
                        self.info = Some("usage: /pr review <number> [--apply]".to_string());
                        return Vec::new();
                    };
                    let apply = parts.contains(&"--apply");
                    return vec![Effect::ReviewPr { number, apply }];
                }
                let title = argument.trim();
                return vec![Effect::CreatePr {
                    title: if title.is_empty() {
                        None
                    } else {
                        Some(title.to_string())
                    },
                }];
            }
            "/ci" => {
                let parts: Vec<&str> = argument.split_whitespace().collect();
                let number = parts
                    .iter()
                    .find(|token| {
                        !token.starts_with("--")
                            && token.trim_start_matches('#').parse::<u64>().is_ok()
                    })
                    .and_then(|token| token.trim_start_matches('#').parse::<u64>().ok());
                let Some(number) = number else {
                    self.info = Some("usage: /ci watch <number> [--once] [--no-fix]".to_string());
                    return Vec::new();
                };
                let once = parts.contains(&"--once");
                let fix = !parts.contains(&"--no-fix");
                return vec![Effect::WatchCi { number, once, fix }];
            }
            "/issue" => {
                let argument = argument.trim();
                if argument.is_empty() {
                    self.info = Some("usage: /issue <n> | /issue list [query]".to_string());
                    return Vec::new();
                }
                return vec![Effect::IssueCommand(argument.to_string())];
            }
            "/commit" => {
                return vec![Effect::CommitCommand(argument.trim().to_string())];
            }
            "/audit" => {
                return vec![Effect::AuditCommand(argument.trim().to_string())];
            }
            "/undo" => {
                return vec![Effect::UndoLast];
            }
            "/checkpoints" => {
                return vec![Effect::ListCheckpoints];
            }
            "/copy" => {
                self.copy_last_reply();
            }
            "/explain" => {
                if argument.is_empty() {
                    return self.explain_context();
                }
                return self.explain_text(argument);
            }
            "/tool" => {
                self.tools_expanded = true;
                self.focus = Focus::Transcript;
                self.scroll_from_bottom = 0;
                self.info = Some("tool output expanded".to_string());
            }
            "/export" => {
                self.export_transcript(argument);
            }
            "/skill" => {
                return self.run_skill_from_command(argument);
            }
            "/model" => {
                self.model_picker = Some(ModelPicker {
                    filter: String::new(),
                    selected: 0,
                });
            }
            "/sessions" => {
                self.session_picker = Some(SessionPicker {
                    selected: 0,
                    confirm_delete: false,
                });
                self.session_search.clear();
                self.session_search_results.clear();
                self.session_import = None;
                return vec![Effect::RefreshSessions];
            }
            "/new" => {
                return vec![Effect::NewSession];
            }
            "/snippet" => {
                let raw = argument.trim();
                let mut parts = raw.splitn(2, char::is_whitespace);
                let name = parts.next().unwrap_or("").trim();
                let args = parts.next().unwrap_or("").trim();
                let report = tipple_config::SnippetLoader::from_env(&self.cwd).load();
                if name.is_empty() {
                    let names: Vec<String> = report
                        .snippets
                        .iter()
                        .map(|snippet| format!("{}: {}", snippet.name, snippet.description))
                        .collect();
                    self.info = Some(names.join(" | "));
                    return Vec::new();
                }
                match report.get(name) {
                    Some(snippet) => {
                        self.input = tipple_config::expand_snippet(snippet, args);
                        self.cursor = self.char_len();
                        self.refresh_mention();
                    }
                    None => {
                        self.info = Some(format!(
                            "no snippet named `{name}` (available: {})",
                            report.names().join(", ")
                        ));
                    }
                }
                return Vec::new();
            }
            "/fork" => {
                let label = argument.trim();
                return vec![Effect::ForkSession(if label.is_empty() {
                    None
                } else {
                    Some(label.to_string())
                })];
            }
            "/find" => {
                self.find = Some(FindState {
                    active: true,
                    ..FindState::default()
                });
                self.find_matches.clear();
                self.focus = Focus::Transcript;
            }
            "/settings" => {
                self.settings_open = true;
                self.settings_selected = 0;
            }
            "/search" => {
                return self.open_workspace_search(argument.to_string());
            }
            "/open" => {
                if argument.is_empty() {
                    return self.open_selected_file();
                }
                return self.open_path_command(argument);
            }
            "/edit" => {
                if self.load_last_user_for_edit() {
                    self.info = Some("editing last message: press Enter to resend".to_string());
                } else {
                    self.messages.push(Message::new(
                        Role::System,
                        "no user message to edit".to_string(),
                    ));
                    self.scroll_from_bottom = 0;
                }
                return Vec::new();
            }
            "/rewind" => {
                if argument.is_empty() {
                    return self.open_rewind_picker();
                }
                let count: usize = match argument.split_whitespace().next().unwrap_or("").parse() {
                    Ok(value) if value >= 1 => value,
                    _ => {
                        self.messages.push(Message::new(
                            Role::System,
                            "usage: /rewind [n] (n counts user messages from the end)".to_string(),
                        ));
                        self.scroll_from_bottom = 0;
                        return Vec::new();
                    }
                };
                match self.user_message_index_from_end(count) {
                    Some(index) => return self.begin_rewind(index),
                    None => {
                        self.messages.push(Message::new(
                            Role::System,
                            format!("cannot rewind {count} user message(s): not enough user turns"),
                        ));
                        self.scroll_from_bottom = 0;
                        return Vec::new();
                    }
                }
            }
            "/theme" => {
                if argument.is_empty() {
                    return self.cycle_theme(1);
                }
                let wanted = argument
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if wanted == "editor" || wanted == "edit" {
                    self.open_theme_editor();
                    return Vec::new();
                }
                if wanted == "picker" || wanted == "pick" || wanted == "list" {
                    self.open_theme_picker();
                    return Vec::new();
                }
                if crate::theme::theme_names().contains(&wanted.as_str()) {
                    self.set_theme(&wanted);
                    return vec![Effect::SaveTheme {
                        theme: self.theme_name.clone(),
                    }];
                }
                let available = crate::theme::theme_names().join(", ");
                self.messages.push(Message::new(
                    Role::System,
                    format!("unknown theme `{}` (available: {available})", argument),
                ));
                return Vec::new();
            }
            "/images" => {
                self.open_image_overlay(attachments);
            }
            "/language" => {
                if argument.is_empty() {
                    let text = self.language.format(
                        "language.current",
                        &[
                            ("code", self.language.code()),
                            ("label", self.language.label()),
                        ],
                    );
                    self.info = Some(text);
                } else if let Some(language) = crate::i18n::Language::from_code(argument) {
                    self.language = language;
                    let text = self.language.format(
                        "language.current",
                        &[("code", language.code()), ("label", language.label())],
                    );
                    self.info = Some(text);
                } else {
                    let codes = crate::i18n::Language::codes();
                    let text = self.language.format(
                        "language.unknown",
                        &[("input", argument), ("codes", &codes)],
                    );
                    self.messages.push(Message::new(Role::System, text));
                    self.scroll_from_bottom = 0;
                }
            }
            "/screen-reader" => {
                self.screen_reader = !self.screen_reader;
                let key = if self.screen_reader {
                    self.reduced_motion = true;
                    self.set_theme("high-contrast");
                    "a11y.screen_reader_on"
                } else {
                    "a11y.screen_reader_off"
                };
                self.info = Some(self.language.t(key).to_string());
            }
            "/mouse" => {
                self.mouse_enabled = !self.mouse_enabled;
                self.prefs_dirty = true;
            }
            "/animations" => {
                self.reduced_motion = !self.reduced_motion;
                self.prefs_dirty = true;
            }
            "/clear" => {
                self.messages.clear();
                self.info = Some("cleared".to_string());
            }
            "/status" => {
                let session = if self.session_id.trim().is_empty() {
                    "none yet — send a prompt to start one".to_string()
                } else {
                    self.session_id.clone()
                };
                let model = if self.provider.trim().is_empty() {
                    self.model.clone()
                } else {
                    format!("{}/{}", self.provider, self.model)
                };
                let queued = self.approval_queue.len() + usize::from(self.approval.is_some());
                let text = format!(
                    "status\nsession {session}\nmodel {model}\ntokens {} ({} in / {} out)\ncwd {}\nqueued {queued}",
                    self.tokens(),
                    self.input_tokens,
                    self.output_tokens,
                    self.cwd
                );
                self.messages.push(Message::new(Role::System, text));
                self.scroll_from_bottom = 0;
            }
            "/help" => {
                self.help_open = true;
            }
            "/quit" => {
                self.quit = true;
                return vec![Effect::Quit];
            }
            _ => {}
        }
        Vec::new()
    }

    fn set_agent_from_command(&mut self, argument: &str) -> Vec<Effect> {
        let name = argument.trim().to_ascii_lowercase();
        if name.is_empty() {
            let available: Vec<&str> = self.agents.iter().map(|(name, _)| name.as_str()).collect();
            self.messages.push(Message::new(
                Role::System,
                format!(
                    "agent: {} (available: {})",
                    self.agent,
                    available.join(", ")
                ),
            ));
            self.scroll_from_bottom = 0;
            return Vec::new();
        }
        if !self.agents.iter().any(|(agent, _)| agent == &name) {
            let available: Vec<&str> = self.agents.iter().map(|(name, _)| name.as_str()).collect();
            self.messages.push(Message::new(
                Role::System,
                format!(
                    "unknown agent: {name} (available: {})",
                    available.join(", ")
                ),
            ));
            self.scroll_from_bottom = 0;
            return Vec::new();
        }
        self.agent = name.clone();
        vec![Effect::SetAgent(name)]
    }

    fn remove_last_image_token(&mut self) {
        let tokens: Vec<&str> = self.input.split_whitespace().collect();
        let Some(position) = tokens
            .iter()
            .rposition(|token| crate::mentions::is_image_path(token))
        else {
            return;
        };
        let mut rebuilt = String::new();
        for (index, token) in tokens.into_iter().enumerate() {
            if index == position {
                continue;
            }
            if !rebuilt.is_empty() {
                rebuilt.push(' ');
            }
            rebuilt.push_str(token);
        }
        self.input = rebuilt;
        self.cursor = self.input.chars().count();
        self.pasted_note = None;
    }

    fn handle_composer_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Enter if shift || alt => self.insert_char('\n'),
            KeyCode::Enter => {
                if !self.is_streaming() {
                    let text = self.input.trim().to_string();
                    if !text.is_empty() {
                        if self
                            .history
                            .last()
                            .map(|last| last != &text)
                            .unwrap_or(true)
                        {
                            self.history.push(text.clone());
                        }
                        self.history_pos = None;
                        self.history_draft = None;
                        self.input.clear();
                        self.cursor = 0;
                        self.mention = None;
                        self.pasted_note = None;
                        self.turn_started_ms = self.elapsed_ms;
                        self.had_user_message = true;
                        let mut effects = Vec::new();
                        if let Some(keep) = self.edit_rewind.take() {
                            let keep = keep.min(self.messages.len());
                            let keep_user_messages = self.user_messages_before(keep);
                            self.messages.truncate(keep);
                            effects.push(Effect::Rewind {
                                keep_user_messages,
                                revert_checkpoint: None,
                            });
                        }
                        self.messages.push(Message {
                            role: Role::User,
                            parts: vec![Part::Text(text.clone())],
                            streaming: false,
                            timestamp: now_millis(),
                        });
                        self.status = Status::Streaming;
                        self.scroll_from_bottom = 0;
                        self.safeguard_banner = None;
                        effects.push(Effect::Submit(text));
                        return effects;
                    }
                }
            }
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.char_len(),
            KeyCode::Char('u') if ctrl => self.clear_line(),
            KeyCode::Char('k') if ctrl => self.kill_to_end(),
            KeyCode::Char('w') if ctrl => self.delete_word_back(),
            KeyCode::Char('h') if ctrl => self.backspace(),
            KeyCode::Char('v') if ctrl => {
                match tipple_provider::clipboard_image() {
                    Ok((bytes, media_type)) => {
                        match tipple_provider::save_attachment(&bytes, Some(&media_type)) {
                            Ok(image) => {
                                if let tipple_provider::ImageSource::Path { path } = &image.source {
                                    self.insert_str(&format!("@{path} "));
                                    self.pasted_note = Some(format!(
                                        "attached image {} ({} bytes)",
                                        image
                                            .dimensions()
                                            .map(|(w, h)| format!("{w}×{h}"))
                                            .unwrap_or_else(|| image.media_type.clone()),
                                        image.size_bytes.unwrap_or(0)
                                    ));
                                }
                                self.refresh_mention();
                            }
                            Err(err) => self.info = Some(format!("cannot attach image: {err}")),
                        }
                    }
                    Err(err) => self.info = Some(format!("clipboard: {err}")),
                }
                return Vec::new();
            }
            KeyCode::Backspace if alt => {
                self.remove_last_image_token();
                return Vec::new();
            }
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete_forward(),
            KeyCode::Left => {
                if !alt {
                    self.cursor = self.cursor.saturating_sub(1);
                }
            }
            KeyCode::Right => {
                if !alt {
                    let len = self.char_len();
                    self.cursor = (self.cursor + 1).min(len);
                }
            }
            KeyCode::Home => self.cursor = self.line_start(),
            KeyCode::End => self.cursor = self.line_end(),
            KeyCode::Up => self.move_or_history_up(),
            KeyCode::Down => self.move_or_history_down(),
            KeyCode::PageUp => self.scroll_up(10),
            KeyCode::PageDown => self.scroll_down(10),
            KeyCode::Esc => {}
            KeyCode::Char(ch) if !ctrl && !alt => self.insert_char(ch),
            _ => {}
        }
        self.refresh_mention();
        Vec::new()
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> Vec<Effect> {
        if !self.mouse_enabled {
            return Vec::new();
        }
        let Some(rects) = self.pane_rects else {
            return Vec::new();
        };
        let col = mouse.column;
        let row = mouse.row;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(sidebar) = rects.sidebar {
                    let edge = sidebar.x;
                    if (col == edge || col + 1 == edge)
                        && row >= sidebar.y
                        && row < sidebar.y + sidebar.height
                    {
                        self.drag = Some(DragState {
                            start_x: col,
                            start_width: sidebar.width,
                        });
                        return Vec::new();
                    }
                    if point_in(sidebar, col, row) {
                        let tab_row = sidebar.y + 2;
                        if row == tab_row && sidebar.width > 2 {
                            let inner_x = col.saturating_sub(sidebar.x + 1);
                            let inner_w = sidebar.width.saturating_sub(2).max(1);
                            let index = (inner_x as usize * 8 / inner_w as usize).min(7);
                            self.tab = SideTab::from_index(index);
                            if self.tab == SideTab::Usage {
                                return vec![Effect::RefreshUsage];
                            }
                            if self.tab == SideTab::Jobs {
                                return vec![Effect::RefreshJobs];
                            }
                            if self.tab == SideTab::Map {
                                return vec![Effect::RefreshMap];
                            }
                        }
                        return Vec::new();
                    }
                }
                if let Some(hit) = self
                    .hits
                    .iter()
                    .find(|hit| point_in(hit_rect(hit), col, row))
                    .copied()
                {
                    self.toggle_hit(hit);
                    return Vec::new();
                }
                if point_in(rects.composer, col, row) {
                    self.focus = Focus::Composer;
                } else if point_in(rects.transcript, col, row) {
                    self.focus = Focus::Transcript;
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(drag) = self.drag {
                    let delta = col as i32 - drag.start_x as i32;
                    let next = drag.start_width as i32 - delta;
                    let max_width = rects
                        .transcript
                        .width
                        .saturating_add(1)
                        .min(SIDEBAR_MAX_PANE) as i32;
                    let clamped = next.clamp(
                        SIDEBAR_MIN_PANE as i32,
                        max_width.max(SIDEBAR_MIN_PANE as i32),
                    );
                    self.sidebar_width = clamped as u16;
                    self.prefs_dirty = true;
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.drag = None;
            }
            MouseEventKind::ScrollUp => {
                if let Some(sidebar) = rects.sidebar {
                    if point_in(sidebar, col, row) {
                        self.sidebar_scroll = self.sidebar_scroll.saturating_sub(3);
                        return Vec::new();
                    }
                }
                self.scroll_up(3);
            }
            MouseEventKind::ScrollDown => {
                if let Some(sidebar) = rects.sidebar {
                    if point_in(sidebar, col, row) {
                        self.sidebar_scroll = self.sidebar_scroll.saturating_add(3);
                        return Vec::new();
                    }
                }
                self.scroll_down(3);
            }
            _ => {}
        }
        Vec::new()
    }

    fn toggle_hit(&mut self, hit: Hit) {
        if let Some(message) = self.messages.get_mut(hit.message) {
            if let Some(part) = message.parts.get_mut(hit.part) {
                match (hit.kind, part) {
                    (HitKind::Tool, Part::Tool(call)) => call.expanded = !call.expanded,
                    (HitKind::Subagent, Part::Subagent(subagent)) => {
                        subagent.expanded = !subagent.expanded
                    }
                    _ => {}
                }
            }
        }
    }

    pub fn char_len(&self) -> usize {
        self.input.chars().count()
    }

    fn chars(&self) -> Vec<char> {
        self.input.chars().collect()
    }

    fn rebuild(&mut self, chars: Vec<char>, cursor: usize) {
        self.input = chars.into_iter().collect();
        self.cursor = cursor.min(self.input.chars().count());
    }

    fn set_input(&mut self, text: &str) {
        self.input = text.to_string();
        self.cursor = self.input.chars().count();
    }

    fn insert_char(&mut self, ch: char) {
        let mut chars = self.chars();
        let pos = self.cursor.min(chars.len());
        chars.insert(pos, ch);
        self.rebuild(chars, pos + 1);
    }

    fn insert_str(&mut self, text: &str) {
        let mut chars = self.chars();
        let pos = self.cursor.min(chars.len());
        let inserted: Vec<char> = text.chars().collect();
        let count = inserted.len();
        chars.splice(pos..pos, inserted);
        self.rebuild(chars, pos + count);
    }

    fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let mut chars = self.chars();
        let pos = self.cursor.min(chars.len());
        if pos > 0 {
            chars.remove(pos - 1);
            self.rebuild(chars, pos - 1);
        }
    }

    fn delete_forward(&mut self) {
        let mut chars = self.chars();
        let pos = self.cursor.min(chars.len());
        if pos < chars.len() {
            chars.remove(pos);
            self.rebuild(chars, pos);
        }
    }

    fn line_bounds(&self, cursor: usize) -> (usize, usize) {
        let chars = self.chars();
        let cursor = cursor.min(chars.len());
        let mut start = cursor;
        while start > 0 && chars[start - 1] != '\n' {
            start -= 1;
        }
        let mut end = cursor;
        while end < chars.len() && chars[end] != '\n' {
            end += 1;
        }
        (start, end)
    }

    fn line_start(&self) -> usize {
        self.line_bounds(self.cursor).0
    }

    fn line_end(&self) -> usize {
        self.line_bounds(self.cursor).1
    }

    fn clear_line(&mut self) {
        let (start, end) = self.line_bounds(self.cursor);
        let mut chars = self.chars();
        chars.drain(start..end);
        self.rebuild(chars, start);
    }

    fn kill_to_end(&mut self) {
        let end = self.line_end();
        let mut chars = self.chars();
        let cursor = self.cursor.min(chars.len());
        if cursor < end {
            chars.drain(cursor..end);
        }
        self.rebuild(chars, cursor);
    }

    fn delete_word_back(&mut self) {
        let chars = self.chars();
        let mut pos = self.cursor.min(chars.len());
        while pos > 0 && chars[pos - 1].is_whitespace() {
            pos -= 1;
        }
        while pos > 0 && !chars[pos - 1].is_whitespace() {
            pos -= 1;
        }
        let mut chars = self.chars();
        let cursor = self.cursor.min(chars.len());
        chars.drain(pos..cursor);
        self.rebuild(chars, pos);
    }

    fn move_or_history_up(&mut self) {
        if self.input.contains('\n') {
            self.move_cursor_vertical(false);
            return;
        }
        if self.input.is_empty() && self.history_pos.is_none() {
            if let Some(index) = self.last_user_message_index() {
                let text = self.messages[index].text();
                self.edit_rewind = Some(index);
                if !self.history.is_empty() {
                    self.history_pos = Some(self.history.len() - 1);
                }
                self.set_input(&text);
                return;
            }
        }
        self.edit_rewind = None;
        if self.history.is_empty() {
            return;
        }
        if self.history_pos.is_none() {
            self.history_draft = Some(self.input.clone());
        }
        let next = match self.history_pos {
            None => self.history.len() - 1,
            Some(pos) => pos.saturating_sub(1),
        };
        self.history_pos = Some(next);
        let text = self.history[next].clone();
        self.set_input(&text);
    }

    fn move_or_history_down(&mut self) {
        if self.input.contains('\n') {
            self.move_cursor_vertical(true);
            return;
        }
        let Some(pos) = self.history_pos else {
            return;
        };
        self.edit_rewind = None;
        if pos + 1 >= self.history.len() {
            self.history_pos = None;
            let draft = self.history_draft.take().unwrap_or_default();
            self.set_input(&draft);
        } else {
            let next = pos + 1;
            self.history_pos = Some(next);
            let text = self.history[next].clone();
            self.set_input(&text);
        }
    }

    fn move_cursor_vertical(&mut self, down: bool) {
        let chars = self.chars();
        let cursor = self.cursor.min(chars.len());
        let line_start = self.line_start();
        let target_col: usize = chars[line_start..cursor]
            .iter()
            .map(|ch| tipple_term::char_width(*ch))
            .sum();
        let (start, end) = if down {
            let line_end = self.line_end();
            if line_end >= chars.len() {
                return;
            }
            let next_start = line_end + 1;
            let next_end = chars[next_start..]
                .iter()
                .position(|ch| *ch == '\n')
                .map(|offset| next_start + offset)
                .unwrap_or(chars.len());
            (next_start, next_end)
        } else {
            if line_start == 0 {
                return;
            }
            let prev_end = line_start - 1;
            let prev_start = chars[..prev_end]
                .iter()
                .rposition(|ch| *ch == '\n')
                .map(|index| index + 1)
                .unwrap_or(0);
            (prev_start, prev_end)
        };
        let mut width = 0usize;
        let mut best = start;
        let mut best_diff = target_col;
        for index in start..end {
            width += tipple_term::char_width(chars[index]);
            let diff = width.abs_diff(target_col);
            if diff <= best_diff {
                best_diff = diff;
                best = index + 1;
            }
        }
        self.cursor = best;
    }
}

pub fn point_in(rect: Rect, x: u16, y: u16) -> bool {
    x >= rect.x
        && x < rect.x.saturating_add(rect.width)
        && y >= rect.y
        && y < rect.y.saturating_add(rect.height)
}

pub fn hit_rect(hit: &Hit) -> Rect {
    Rect::new(hit.x, hit.y, hit.width, 1)
}

pub fn role_label_for_copy(role: Role) -> String {
    match role {
        Role::User => "user".to_string(),
        Role::Assistant => "assistant".to_string(),
        Role::Tool => "tool".to_string(),
        Role::System => "system".to_string(),
        Role::Divider => "divider".to_string(),
    }
}

pub fn explain_prompt(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~~") {
        return format!("Explain this:\n\n{trimmed}");
    }
    let fence = if trimmed.contains("```") {
        "~~~~"
    } else {
        "```"
    };
    format!("Explain this:\n\n{fence}\n{trimmed}\n{fence}")
}

pub fn extract_last_code_block(text: &str) -> Option<String> {
    let mut blocks: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            match current.take() {
                Some(block) => blocks.push(block),
                None => current = Some(String::new()),
            }
            continue;
        }
        if let Some(block) = current.as_mut() {
            if !block.is_empty() {
                block.push('\n');
            }
            block.push_str(line);
        }
    }
    blocks.pop().or(current)
}

pub fn default_models() -> Vec<ModelOption> {
    vec![
        ModelOption {
            provider: "anthropic".to_string(),
            id: "claude-sonnet".to_string(),
        },
        ModelOption {
            provider: "anthropic".to_string(),
            id: "claude-opus".to_string(),
        },
        ModelOption {
            provider: "openai".to_string(),
            id: "gpt-5-codex".to_string(),
        },
        ModelOption {
            provider: "openai".to_string(),
            id: "gpt-4.1".to_string(),
        },
        ModelOption {
            provider: "local".to_string(),
            id: "qwen3-coder".to_string(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn shift_key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::SHIFT))
    }

    fn ctrl(ch: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL))
    }

    fn typed(state: &mut TuiState, text: &str) {
        for ch in text.chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
        Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    #[test]
    fn typing_builds_the_composer_input() {
        let mut state = TuiState::new();
        typed(&mut state, "hi there");
        assert_eq!(state.input, "hi there");
        assert_eq!(state.cursor, 8);
        state.apply(key(KeyCode::Backspace));
        assert_eq!(state.input, "hi ther");
    }

    #[test]
    fn cursor_moves_and_inserts_mid_text() {
        let mut state = TuiState::new();
        typed(&mut state, "helo");
        state.apply(key(KeyCode::Left));
        typed(&mut state, "l");
        assert_eq!(state.input, "hello");
        assert_eq!(state.cursor, 4);
        state.apply(key(KeyCode::Right));
        assert_eq!(state.cursor, 5);
        state.apply(key(KeyCode::Home));
        state.apply(key(KeyCode::Delete));
        assert_eq!(state.input, "ello");
    }

    #[test]
    fn home_end_and_ctrl_a_e_jump_to_line_bounds() {
        let mut state = TuiState::new();
        typed(&mut state, "abc def");
        state.apply(ctrl('a'));
        assert_eq!(state.cursor, 0);
        state.apply(ctrl('e'));
        assert_eq!(state.cursor, 7);
        state.apply(key(KeyCode::Home));
        assert_eq!(state.cursor, 0);
        state.apply(key(KeyCode::End));
        assert_eq!(state.cursor, 7);
    }

    #[test]
    fn ctrl_w_closes_current_tab_instead_of_editing() {
        let mut state = TuiState::new();
        typed(&mut state, "fix the build");
        let effects = state.apply(ctrl('w'));
        assert!(effects.is_empty());
        assert_eq!(state.session_tabs.len(), 1);
        assert_eq!(state.input, "");
    }

    #[test]
    fn shift_enter_inserts_newline_and_enter_submits() {
        let mut state = TuiState::new();
        typed(&mut state, "line one");
        state.apply(shift_key(KeyCode::Enter));
        typed(&mut state, "line two");
        assert_eq!(state.input, "line one\nline two");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::Submit("line one\nline two".to_string())]
        );
        assert_eq!(state.input, "");
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].role, Role::User);
        assert_eq!(state.status, Status::Streaming);
    }

    #[test]
    fn multiline_arrow_keys_move_cursor_between_lines() {
        let mut state = TuiState::new();
        typed(&mut state, "abc");
        state.apply(shift_key(KeyCode::Enter));
        typed(&mut state, "def");
        state.apply(key(KeyCode::Up));
        assert_eq!(state.cursor, 3);
        state.apply(key(KeyCode::Down));
        assert_eq!(state.cursor, 7);
    }

    #[test]
    fn history_navigation_restores_previous_prompts() {
        let mut state = TuiState::new();
        typed(&mut state, "first");
        state.apply(key(KeyCode::Enter));
        state.apply(Event::App(AppEvent::MessageCompleted));
        typed(&mut state, "second");
        state.apply(key(KeyCode::Enter));
        state.apply(Event::App(AppEvent::MessageCompleted));
        assert_eq!(state.history, vec!["first", "second"]);
        state.apply(key(KeyCode::Up));
        assert_eq!(state.input, "second");
        state.apply(key(KeyCode::Up));
        assert_eq!(state.input, "first");
        state.apply(key(KeyCode::Down));
        assert_eq!(state.input, "second");
        state.apply(key(KeyCode::Down));
        assert_eq!(state.input, "");
    }

    #[test]
    fn vertical_cursor_movement_uses_display_columns_for_wide_glyphs() {
        let mut state = TuiState::new();
        state.input = "你好\nab".to_string();
        state.cursor = 5;
        state.apply(key(KeyCode::Up));
        assert_eq!(state.cursor, 1);
    }

    #[test]
    fn history_down_clears_edit_rewind_and_stops_at_ends() {
        let mut state = TuiState::new();
        prompt(&mut state, "first");
        prompt(&mut state, "second");
        state.apply(key(KeyCode::Up));
        assert_eq!(state.input, "second");
        assert!(state.edit_rewind.is_some());
        state.apply(key(KeyCode::Up));
        assert_eq!(state.input, "first");
        state.apply(key(KeyCode::Up));
        assert_eq!(state.input, "first");
        state.apply(key(KeyCode::Down));
        assert_eq!(state.input, "second");
        state.apply(key(KeyCode::Down));
        assert_eq!(state.input, "");
        assert!(state.edit_rewind.is_none());
        state.apply(key(KeyCode::Down));
        assert_eq!(state.input, "");
        typed(&mut state, "fresh");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects
            .iter()
            .any(|effect| matches!(effect, Effect::Submit(text) if text == "fresh")));
        assert!(!effects
            .iter()
            .any(|effect| matches!(effect, Effect::Rewind { .. })));
    }

    #[test]
    fn history_recall_restores_composer_draft() {
        let mut state = TuiState::new();
        state.history = vec!["previous".to_string()];
        typed(&mut state, "my draft");
        state.apply(key(KeyCode::Up));
        assert_eq!(state.input, "previous");
        state.apply(key(KeyCode::Down));
        assert_eq!(state.input, "my draft");
        assert!(state.history_pos.is_none());
    }

    #[test]
    fn escape_clear_resets_history_and_edit_rewind() {
        let mut state = TuiState::new();
        prompt(&mut state, "first");
        prompt(&mut state, "second");
        state.apply(key(KeyCode::Up));
        assert_eq!(state.input, "second");
        assert!(state.edit_rewind.is_some());
        state.apply(key(KeyCode::Esc));
        assert!(state.input.is_empty());
        assert!(state.edit_rewind.is_none());
        assert!(state.history_pos.is_none());
        typed(&mut state, "fresh");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects
            .iter()
            .any(|effect| matches!(effect, Effect::Submit(text) if text == "fresh")));
        assert!(!effects
            .iter()
            .any(|effect| matches!(effect, Effect::Rewind { .. })));
        state.apply(Event::App(AppEvent::MessageCompleted));
        state.apply(key(KeyCode::Up));
        assert_eq!(state.input, "fresh");
    }

    #[test]
    fn enter_ignores_blank_input() {
        let mut state = TuiState::new();
        typed(&mut state, "   ");
        assert!(state.apply(key(KeyCode::Enter)).is_empty());
        assert_eq!(state.status, Status::Idle);
    }

    #[test]
    fn enter_is_ignored_while_streaming() {
        let mut state = TuiState::new();
        typed(&mut state, "one");
        state.apply(key(KeyCode::Enter));
        typed(&mut state, "two");
        assert!(state.apply(key(KeyCode::Enter)).is_empty());
        assert_eq!(state.input, "two");
    }

    #[test]
    fn stream_reset_drops_partial_assistant_text_and_reasoning() {
        let mut state = TuiState::new();
        state.apply_app(AppEvent::MessageStarted(Role::Assistant));
        state.apply_app(AppEvent::ReasoningDelta("thinking".to_string()));
        state.apply_app(AppEvent::Delta("partial answer".to_string()));
        state.apply_app(AppEvent::StreamReset {
            text: String::new(),
            thinking: String::new(),
        });
        let message = state.messages.last().expect("assistant message kept");
        assert!(
            message.parts.is_empty(),
            "partial parts cleared: {:?}",
            message.parts
        );
        state.apply_app(AppEvent::Delta("complete".to_string()));
        let message = state.messages.last().expect("assistant message kept");
        assert_eq!(message.parts, vec![Part::Text("complete".to_string())]);
    }

    #[test]
    fn stream_reset_keeps_the_text_committed_before_the_failed_attempt() {
        let mut state = TuiState::new();
        state.apply_app(AppEvent::MessageStarted(Role::Assistant));
        state.apply_app(AppEvent::Delta("first half ".to_string()));
        state.apply_app(AppEvent::Delta("second".to_string()));
        state.apply_app(AppEvent::StreamReset {
            text: "first half ".to_string(),
            thinking: String::new(),
        });
        state.apply_app(AppEvent::Delta("third".to_string()));
        let message = state.messages.last().expect("assistant message kept");
        assert_eq!(
            message.parts,
            vec![Part::Text("first half third".to_string())]
        );
    }

    #[test]
    fn esc_clears_input_then_interrupts_then_quits() {
        let mut state = TuiState::new();
        typed(&mut state, "draft");
        assert!(state.apply(key(KeyCode::Esc)).is_empty());
        assert_eq!(state.input, "");

        state.apply_app(AppEvent::MessageStarted(Role::Assistant));
        state.apply_app(AppEvent::Delta("partial".to_string()));
        let effects = state.apply(key(KeyCode::Esc));
        assert_eq!(effects, vec![Effect::Interrupt]);
        assert!(!state.is_streaming());

        let effects = state.apply(key(KeyCode::Esc));
        assert_eq!(effects, vec![Effect::Quit]);
        assert!(state.quit);
    }

    #[test]
    fn esc_interrupts_streaming_without_discarding_the_draft() {
        let mut state = TuiState::new();
        state.apply_app(AppEvent::MessageStarted(Role::Assistant));
        state.apply_app(AppEvent::Delta("partial".to_string()));
        typed(&mut state, "next prompt");
        let effects = state.apply(key(KeyCode::Esc));
        assert_eq!(effects, vec![Effect::Interrupt]);
        assert!(!state.is_streaming());
        assert_eq!(state.input, "next prompt");
        assert_eq!(state.cursor, 11);
        state.apply(key(KeyCode::Esc));
        assert_eq!(state.input, "");
    }

    #[test]
    fn ctrl_c_always_quits() {
        let mut state = TuiState::new();
        typed(&mut state, "x");
        let effects = state.apply(ctrl('c'));
        assert_eq!(effects, vec![Effect::Quit]);
        assert!(state.quit);
    }

    #[test]
    fn q_quits_when_composer_is_empty_and_idle() {
        let mut state = TuiState::new();
        let effects = state.apply(key(KeyCode::Char('q')));
        assert_eq!(effects, vec![Effect::Quit]);
        assert!(state.quit);
    }

    #[test]
    fn q_types_when_composer_has_text() {
        let mut state = TuiState::new();
        typed(&mut state, "a");
        typed(&mut state, "q");
        assert_eq!(state.input, "aq");
        assert!(!state.quit);
    }

    #[test]
    fn tab_toggles_focus_and_transcript_keys_scroll() {
        let mut state = TuiState::new();
        assert_eq!(state.focus, Focus::Composer);
        state.apply(key(KeyCode::Tab));
        assert_eq!(state.focus, Focus::Transcript);
        state.apply(key(KeyCode::Char('k')));
        state.apply(key(KeyCode::Char('k')));
        assert_eq!(state.scroll_from_bottom, 2);
        state.apply(key(KeyCode::Char('j')));
        assert_eq!(state.scroll_from_bottom, 1);
        state.apply(key(KeyCode::Char('G')));
        assert_eq!(state.scroll_from_bottom, 0);
    }

    #[test]
    fn transcript_pages_and_home_end_scroll() {
        let mut state = TuiState::new();
        state.focus = Focus::Transcript;
        state.apply(key(KeyCode::PageUp));
        assert_eq!(state.scroll_from_bottom, 10);
        state.apply(key(KeyCode::PageUp));
        assert_eq!(state.scroll_from_bottom, 20);
        state.apply(key(KeyCode::PageDown));
        assert_eq!(state.scroll_from_bottom, 10);
        state.apply(key(KeyCode::Home));
        assert!(state.scroll_from_bottom >= usize::MAX / 2);
        state.apply(key(KeyCode::End));
        assert_eq!(state.scroll_from_bottom, 0);
        state.apply(key(KeyCode::Up));
        assert_eq!(state.scroll_from_bottom, 1);
        state.apply(key(KeyCode::Down));
        assert_eq!(state.scroll_from_bottom, 0);
    }

    #[test]
    fn streaming_events_keep_the_scrolled_transcript_position() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("first".to_string())));
        assert_eq!(state.scroll_from_bottom, 0);
        state.scroll_from_bottom = 12;
        state.apply(Event::App(AppEvent::Delta(" more".to_string())));
        assert_eq!(state.scroll_from_bottom, 12);
        state.apply(Event::App(AppEvent::ReasoningDelta("think".to_string())));
        assert_eq!(state.scroll_from_bottom, 12);
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "read".to_string(),
            summary: "{\"path\":\"src/lib.rs\"}".to_string(),
        }));
        assert_eq!(state.scroll_from_bottom, 12);
        state.apply(Event::App(AppEvent::SubagentEvent {
            subagent_id: "sub-1".to_string(),
            text: "working".to_string(),
        }));
        assert_eq!(state.scroll_from_bottom, 12);
        state.focus = Focus::Transcript;
        state.apply(key(KeyCode::Char('G')));
        assert_eq!(state.scroll_from_bottom, 0);
        state.apply(Event::App(AppEvent::Delta(" tail".to_string())));
        assert_eq!(state.scroll_from_bottom, 0);
    }

    #[test]
    fn transcript_toggles_expand_reasoning_tools_subagents_and_tabs() {
        let mut state = TuiState::new();
        state.apply(key(KeyCode::Tab));
        assert!(!state.reasoning_expanded);
        state.apply(key(KeyCode::Char('r')));
        assert!(state.reasoning_expanded);
        state.apply(key(KeyCode::Char('t')));
        assert!(state.tools_expanded);
        state.apply(key(KeyCode::Char('s')));
        assert!(state.subagents_expanded);
        state.apply(key(KeyCode::Char('2')));
        assert_eq!(state.tab, SideTab::Diff);
        state.apply(key(KeyCode::Char('3')));
        assert_eq!(state.tab, SideTab::Todo);
        state.apply(key(KeyCode::Char('4')));
        assert_eq!(state.tab, SideTab::Usage);
        state.apply(key(KeyCode::Char('1')));
        assert_eq!(state.tab, SideTab::Files);
    }

    #[test]
    fn safeguard_blocked_event_sets_banner_and_system_message() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SafeguardBlocked {
            rule: "malware.create".to_string(),
            category: "malware and ransomware".to_string(),
            message: "Tipple Safeguard blocked tool shell: rule malware.create".to_string(),
            decision: "block".to_string(),
            tool: Some("shell".to_string()),
        }));
        let banner = state.safeguard_banner.clone().unwrap();
        assert!(banner.contains("Safeguard blocked"));
        assert!(banner.contains("malware.create"));
        assert!(banner.contains("tool shell"));
        assert!(state
            .messages
            .iter()
            .any(|message| message.text().contains("Safeguard blocked tool shell")));
        let effects = state.apply(key(KeyCode::Char('h')));
        assert!(effects.is_empty());
        typed(&mut state, "fix the tests");
        state.apply(key(KeyCode::Enter));
        assert!(state.safeguard_banner.is_none());
    }

    #[test]
    fn ctrl_b_toggles_sidebar() {
        let mut state = TuiState::new();
        assert!(!state.sidebar_open);
        state.apply(ctrl('b'));
        assert!(state.sidebar_open);
    }

    #[test]
    fn map_tab_key_requests_map_and_updates_panel_state() {
        let mut state = TuiState::new();
        state.apply(key(KeyCode::Tab));
        let effects = state.apply(key(KeyCode::Char('8')));
        assert_eq!(state.tab, SideTab::Map);
        assert_eq!(effects, vec![Effect::RefreshMap]);
        state.apply(Event::App(AppEvent::MapUpdated(MapView {
            files: vec![MapFileView {
                path: "src/lib.rs".to_string(),
                language: "rust".to_string(),
                rank_micros: 250_000,
                symbols: vec!["fn entry:1".to_string()],
                deps: vec!["src/util.rs".to_string()],
                dependents: 2,
            }],
            total_files: 1,
            total_symbols: 1,
            edges: 1,
        })));
        let map = state.map.as_ref().unwrap();
        assert_eq!(map.files.len(), 1);
        assert_eq!(map.files[0].path, "src/lib.rs");
        assert_eq!(map.total_symbols, 1);
        state.tab = SideTab::Files;
        let effects = state.run_palette_action("tab.map");
        assert_eq!(effects, vec![Effect::RefreshMap]);
        assert_eq!(state.tab, SideTab::Map);
    }

    #[test]
    fn jobs_tab_key_requests_jobs_and_updates_panel_state() {
        let mut state = TuiState::new();
        state.apply(key(KeyCode::Tab));
        let effects = state.apply(key(KeyCode::Char('7')));
        assert_eq!(state.tab, SideTab::Jobs);
        assert_eq!(effects, vec![Effect::RefreshJobs]);
        state.apply(Event::App(AppEvent::JobsUpdated {
            jobs: vec![JobView {
                id: "job-1".to_string(),
                command: "sleep 30".to_string(),
                status: "running".to_string(),
                pid: 7,
                elapsed_ms: 1200,
                running: true,
            }],
            output: Some(JobOutput {
                id: "job-1".to_string(),
                lines: vec!["line".to_string()],
            }),
        }));
        assert_eq!(state.jobs.len(), 1);
        assert_eq!(state.jobs[0].status, "running");
        assert_eq!(
            state.jobs_output.as_ref().unwrap().lines,
            vec!["line".to_string()]
        );
        state.tab = SideTab::Files;
        let effects = state.run_palette_action("tab.jobs");
        assert_eq!(effects, vec![Effect::RefreshJobs]);
        assert_eq!(state.tab, SideTab::Jobs);
    }

    #[test]
    fn slash_opens_palette_and_filters() {
        let mut state = TuiState::new();
        typed(&mut state, "/");
        assert!(state.palette_active());
        assert_eq!(state.palette_matches().len(), COMMANDS.len());
        assert!(state
            .palette_matches()
            .iter()
            .any(|(name, _)| name == "/pr"));
        typed(&mut state, "he");
        assert_eq!(state.palette_matches().len(), 1);
        assert_eq!(state.palette_matches()[0].0, "/help");
        state.apply(key(KeyCode::Tab));
        assert_eq!(state.input, "/help");
    }

    #[test]
    fn unknown_slash_command_shows_help_hint() {
        let mut state = TuiState::new();
        typed(&mut state, "/nope");
        assert!(state.palette_active());
        assert!(state.palette_matches().is_empty());
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state.input.is_empty());
        let last = state.messages.last().expect("system message");
        assert_eq!(last.role, Role::System);
        let text = last
            .parts
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
        assert!(text.contains("unknown command /nope"), "{text}");
        assert!(text.contains("/help"), "{text}");
    }

    #[test]
    fn status_slash_command_reports_compact_summary() {
        let mut state = TuiState::new();
        assert!(state
            .palette_matches()
            .iter()
            .any(|(name, _)| name == "/status"));
        state.session_id = "abc123".to_string();
        state.provider = "anthropic".to_string();
        state.model = "claude-sonnet-4-5".to_string();
        state.input_tokens = 120;
        state.output_tokens = 30;
        state.cwd = "/tmp/project".to_string();
        state.approval_queue.push(ApprovalPrompt {
            request_id: 1,
            tool: "shell".to_string(),
            input: "ls".to_string(),
        });
        let effects = state.execute_command("/status");
        assert!(effects.is_empty());
        let last = state.messages.last().expect("status message");
        assert_eq!(last.role, Role::System);
        let text = last
            .parts
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
        assert!(text.contains("session abc123"), "{text}");
        assert!(text.contains("model anthropic/claude-sonnet-4-5"), "{text}");
        assert!(text.contains("tokens 150 (120 in / 30 out)"), "{text}");
        assert!(text.contains("cwd /tmp/project"), "{text}");
        assert!(text.contains("queued 1"), "{text}");
        let mut fresh = TuiState::new();
        fresh.session_id.clear();
        fresh.execute_command("/status");
        let last = fresh.messages.last().expect("status message");
        let text = last
            .parts
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
        assert!(text.contains("session none yet"), "{text}");
    }

    #[test]
    fn palette_enter_runs_selected_partial_command() {
        let mut state = TuiState::new();
        typed(&mut state, "/he");
        assert!(state.palette_active());
        assert_eq!(state.palette_matches()[0].0, "/help");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state.help_open);
        assert!(state.input.is_empty());
    }

    #[test]
    fn palette_enter_runs_help_and_clear_commands() {
        let mut state = TuiState::new();
        typed(&mut state, "/help");
        state.apply(key(KeyCode::Enter));
        assert!(state.help_open);
        assert_eq!(state.input, "");
        state.apply(key(KeyCode::Esc));
        assert!(!state.help_open);

        state.messages.push(Message::new(Role::User, "x"));
        typed(&mut state, "/clear");
        state.apply(key(KeyCode::Enter));
        assert!(state.messages.is_empty());
    }

    #[test]
    fn palette_toggles_mouse_and_animations() {
        let mut state = TuiState::new();
        assert!(state.mouse_enabled);
        assert!(!state.reduced_motion);
        typed(&mut state, "/mouse");
        state.apply(key(KeyCode::Enter));
        assert!(!state.mouse_enabled);
        assert!(state.prefs_dirty);
        state.prefs_dirty = false;
        typed(&mut state, "/animations");
        state.apply(key(KeyCode::Enter));
        assert!(state.reduced_motion);
        assert!(state.prefs_dirty);
    }

    #[test]
    fn palette_model_command_opens_picker_and_selection_switches_model() {
        let mut state = TuiState::new();
        typed(&mut state, "/model");
        state.apply(key(KeyCode::Enter));
        assert!(state.model_picker.is_some());
        typed(&mut state, "gpt");
        assert_eq!(state.filtered_models().len(), 2);
        state.apply(key(KeyCode::Down));
        state.apply(key(KeyCode::Enter));
        assert!(state.model_picker.is_none());
        assert_eq!(state.provider, "openai");
        assert_eq!(state.model, "gpt-4.1");
    }

    #[test]
    fn palette_quit_command_quits() {
        let mut state = TuiState::new();
        typed(&mut state, "/quit");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::Quit]);
        assert!(state.quit);
    }

    #[test]
    fn picker_escape_cancels_without_changing_model() {
        let mut state = TuiState::new();
        typed(&mut state, "/model");
        state.apply(key(KeyCode::Enter));
        state.apply(key(KeyCode::Down));
        state.apply(key(KeyCode::Esc));
        assert!(state.model_picker.is_none());
        assert_eq!(state.model, "claude-sonnet");
    }

    #[test]
    fn app_events_stream_parts_into_one_message() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ReasoningDelta(
            "thinking ".to_string(),
        )));
        state.apply(Event::App(AppEvent::ReasoningDelta("hard".to_string())));
        state.apply(Event::App(AppEvent::Delta("Hello".to_string())));
        state.apply(Event::App(AppEvent::Delta(", world".to_string())));
        let message = &state.messages[0];
        assert_eq!(message.reasoning(), "thinking hard");
        assert_eq!(message.text(), "Hello, world");
        assert!(message.streaming);
        state.apply(Event::App(AppEvent::MessageCompleted));
        assert!(!state.messages[0].streaming);
        assert!(!state.is_streaming());
    }

    #[test]
    fn app_events_track_tool_call_lifecycle() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "read_file".to_string(),
            summary: "src/lib.rs".to_string(),
        }));
        assert_eq!(state.messages[0].tools()[0].status, ToolStatus::Running);
        state.apply(Event::App(AppEvent::ToolCallProgress(
            "line1\n".to_string(),
        )));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
        let call = state.messages[0].tools()[0].clone();
        assert_eq!(call.status, ToolStatus::Done);
        assert_eq!(call.output, "line1\n");
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "cargo test".to_string(),
            summary: "".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: false }));
        assert_eq!(state.messages[0].tools()[1].status, ToolStatus::Failed);
    }

    #[test]
    fn tool_call_completed_advances_each_running_call_once() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "read_file".to_string(),
            summary: "a.rs".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "read_file".to_string(),
            summary: "b.rs".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: false }));
        let tools = state.messages[0].tools();
        assert_eq!(tools[0].status, ToolStatus::Failed);
        assert_eq!(tools[1].status, ToolStatus::Done);
    }

    #[test]
    fn compacted_and_subagent_events_update_transcript() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::Compacted { saved_tokens: 1200 }));
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].role, Role::Divider);
        assert!(state.messages[0].text().contains("saved 1200 tokens"));

        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::SubagentEvent {
            subagent_id: "sub-1".to_string(),
            text: "working on it".to_string(),
        }));
        state.apply(Event::App(AppEvent::SubagentEvent {
            subagent_id: "sub-1".to_string(),
            text: " done".to_string(),
        }));
        state.apply(Event::App(AppEvent::SubagentEvent {
            subagent_id: "sub-2".to_string(),
            text: "second".to_string(),
        }));
        let subagents = state.messages[1].subagents();
        assert_eq!(subagents.len(), 2);
        assert_eq!(subagents[0].id, "sub-1");
        assert_eq!(subagents[0].text, "working on it done");
        assert_eq!(subagents[1].id, "sub-2");
    }

    #[test]
    fn side_panel_data_events_populate_state() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::FilesUpdated(vec![FileEntry {
            path: "src/lib.rs".to_string(),
            status: Some('M'),
        }])));
        state.apply(Event::App(AppEvent::DiffUpdated(vec![DiffLine {
            kind: '+',
            text: "added line".to_string(),
        }])));
        state.apply(Event::App(AppEvent::TodoUpdated(vec![TodoItem {
            text: "ship slice".to_string(),
            done: false,
        }])));
        assert_eq!(state.files.len(), 1);
        assert_eq!(state.diff[0].kind, '+');
        assert_eq!(state.todos[0].text, "ship slice");
    }

    #[test]
    fn ticks_advance_animation_clocks() {
        let mut state = TuiState::new();
        state.apply(Event::Tick(240));
        assert_eq!(state.elapsed_ms, 240);
        assert_eq!(state.spinner_frame(), SPINNER_FRAMES[3]);
        assert_eq!(state.frame_timeout_ms(), ACTIVE_FRAME_MS);
        state.apply_app(AppEvent::Info("x".to_string()));
        state.had_user_message = true;
        assert_eq!(state.frame_timeout_ms(), IDLE_FRAME_MS);
    }

    #[test]
    fn reduced_motion_freezes_animation_clock() {
        let mut state = TuiState::new();
        state.reduced_motion = true;
        state.apply(Event::Tick(240));
        assert_eq!(state.spinner_frame(), SPINNER_FRAMES[0]);
        assert_eq!(state.shimmer_phase(), 0.25);
        assert_eq!(state.overlay_progress(), 1.0);
        assert_eq!(state.frame_timeout_ms(), IDLE_FRAME_MS);
    }

    #[test]
    fn overlay_animation_progresses_to_completion() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(key(KeyCode::Tab));
        state.apply(key(KeyCode::Char('?')));
        assert!(state.help_open);
        assert_eq!(state.overlay_progress(), 0.0);
        state.apply(Event::Tick(75));
        let progress = state.overlay_progress();
        assert!(progress > 0.4 && progress < 0.6);
        state.apply(Event::Tick(200));
        assert_eq!(state.overlay_progress(), 1.0);
        assert!(!state.overlay_animating());
    }

    #[test]
    fn paste_keeps_newlines_and_shows_a_collapsed_note() {
        let mut state = TuiState::new();
        state.apply(Event::Paste("line1\nline2".to_string()));
        assert_eq!(state.input, "line1\nline2");
        assert_eq!(state.cursor, 11);
        assert_eq!(
            state.pasted_note.as_deref(),
            Some("pasted 2 lines · 11 chars")
        );
        assert!(!state.is_streaming());
        assert!(state.messages.is_empty());
    }

    #[test]
    fn paste_inserts_a_large_payload_in_the_middle_of_the_draft() {
        let mut state = TuiState::new();
        state.set_input("head tail");
        state.cursor = 5;
        let payload: String = "x".repeat(120_000);
        let started = std::time::Instant::now();
        state.apply(Event::Paste(payload.clone()));
        let elapsed = started.elapsed();
        assert_eq!(state.input.chars().count(), 9 + 120_000);
        assert!(state.input.starts_with("head xxxxxxxxxx"));
        assert!(state.input.ends_with("tail"));
        assert_eq!(state.cursor, 5 + 120_000);
        assert!(elapsed.as_secs() < 2, "paste took {elapsed:?}");
    }

    #[test]
    fn paste_single_line_has_no_note_and_submit_clears_it() {
        let mut state = TuiState::new();
        state.apply(Event::Paste("hello".to_string()));
        assert_eq!(state.input, "hello");
        assert!(state.pasted_note.is_none());
        state.apply(Event::Paste("a\nb".to_string()));
        assert!(state.pasted_note.is_some());
        state.apply(key(KeyCode::Enter));
        assert!(state.pasted_note.is_none());
        assert_eq!(state.input, "");
    }

    #[test]
    fn mention_picker_filters_inserts_and_closes() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::WorkspaceFiles(vec![
            "src/lib.rs".to_string(),
            "src/main.rs".to_string(),
            "docs/ui.md".to_string(),
        ])));
        typed(&mut state, "check @sr");
        let mention = state.mention.clone().expect("mention active");
        assert_eq!(mention.query, "sr");
        let matches = state.mention_matches();
        assert_eq!(matches.len(), 2);
        assert!(matches.iter().all(|path| path.starts_with("src/")));
        state.apply(key(KeyCode::Down));
        let expected = state.mention_matches()[1].clone();
        state.apply(key(KeyCode::Tab));
        assert_eq!(state.input, format!("check @{expected} "));
        assert!(state.mention.is_none());
        assert_eq!(state.cursor, state.input.chars().count());
    }

    #[test]
    fn refreshing_workspace_files_clamps_the_mention_selection() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::WorkspaceFiles(vec![
            "src/a.rs".to_string(),
            "src/b.rs".to_string(),
            "src/c.rs".to_string(),
        ])));
        typed(&mut state, "@src");
        state.apply(key(KeyCode::Down));
        state.apply(key(KeyCode::Down));
        assert_eq!(state.mention_index(), 2);
        state.apply(Event::App(AppEvent::WorkspaceFiles(vec![
            "src/a.rs".to_string()
        ])));
        assert_eq!(state.mention.as_ref().unwrap().selected, 0);
        state.apply(Event::App(AppEvent::WorkspaceFiles(vec![
            "src/a.rs".to_string(),
            "src/b.rs".to_string(),
            "src/c.rs".to_string(),
        ])));
        assert_eq!(state.mention.as_ref().unwrap().selected, 0);
    }

    #[test]
    fn mention_enter_accepts_and_esc_closes_without_changing_input() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::WorkspaceFiles(vec![
            "part/tui/src/ui.rs".to_string(),
        ])));
        typed(&mut state, "@ui");
        state.apply(key(KeyCode::Enter));
        assert_eq!(state.input, "@part/tui/src/ui.rs ");
        assert!(state.messages.is_empty());
        assert_eq!(state.mention_matches().len(), 0);
        typed(&mut state, "@");
        assert!(state.mention.is_some());
        state.apply(key(KeyCode::Esc));
        assert!(state.mention.is_none());
        assert_eq!(state.input, "@part/tui/src/ui.rs @");
    }

    #[test]
    fn mention_picker_ignores_plain_text_and_handles_backspace() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::WorkspaceFiles(vec![
            "src/lib.rs".to_string()
        ])));
        typed(&mut state, "plain");
        assert!(state.mention.is_none());
        typed(&mut state, " @");
        assert!(state.mention.is_some());
        state.apply(key(KeyCode::Backspace));
        assert!(state.mention.is_none());
        assert_eq!(state.input, "plain ");
    }

    #[test]
    fn template_commands_join_the_palette_and_submit_for_expansion() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::TemplatesLoaded(vec![(
            "/review".to_string(),
            "Review a diff".to_string(),
        )])));
        typed(&mut state, "/rev");
        let matches = state.palette_matches();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].0, "/review");
        assert_eq!(matches[0].1, "Review a diff");
        state.apply(key(KeyCode::Tab));
        assert_eq!(state.input, "/review");
        typed(&mut state, " src/lib.rs");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::SubmitTemplate("/review src/lib.rs".to_string())]
        );
        assert_eq!(state.input, "");
    }

    #[test]
    fn fork_command_emits_session_fork_effect() {
        let mut state = TuiState::new();
        let effects = state.execute_command("/fork alt-branch");
        assert_eq!(
            effects,
            vec![Effect::ForkSession(Some("alt-branch".to_string()))]
        );
        assert_eq!(
            state.execute_command("/fork"),
            vec![Effect::ForkSession(None)]
        );
    }

    #[test]
    fn snippet_command_places_cursor_in_characters() {
        let root = std::env::temp_dir().join(format!("tipple-snippet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join(".tippletree").join("snippets");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("wide.md"),
            "---\nname: wide\ndescription: multibyte\n---\nExplain — café $ARGUMENTS\n",
        )
        .unwrap();
        let mut state = TuiState::new();
        state.cwd = root.display().to_string();
        state.execute_command("/snippet wide src/lib.rs");
        assert!(state.input.contains("café"));
        assert_eq!(state.cursor, state.input.chars().count());
        state.apply(key(KeyCode::Left));
        assert_eq!(state.cursor, state.input.chars().count() - 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_slash_command_with_arguments_still_submits_for_resolution() {
        let mut state = TuiState::new();
        typed(&mut state, "/custom arg");
        assert!(state.palette_matches().is_empty());
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::SubmitTemplate("/custom arg".to_string())]
        );
    }

    #[test]
    fn settings_toggle_word_wrap() {
        let mut state = TuiState::new();
        assert!(state.wrap);
        state.settings_open = true;
        state.settings_selected = 0;
        for _ in 0..3 {
            state.apply(key(KeyCode::Down));
        }
        assert_eq!(state.settings_selected, 3);
        state.apply(key(KeyCode::Enter));
        assert!(!state.wrap);
        assert!(state.prefs_dirty);
        state.apply(key(KeyCode::Enter));
        assert!(state.wrap);
        for _ in 0..3 {
            state.apply(key(KeyCode::Down));
        }
        assert_eq!(state.settings_selected, 6);
    }

    #[test]
    fn tool_call_records_its_start_time_for_elapsed_rendering() {
        let mut state = TuiState::new();
        state.apply(Event::Tick(1500));
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "bash".to_string(),
            summary: "ls".to_string(),
        }));
        let started = match &state.messages[0].parts[0] {
            Part::Tool(call) => call.started_ms,
            _ => panic!("expected a tool part"),
        };
        assert_eq!(started, 1500);
        state.apply(Event::Tick(2500));
        assert_eq!(state.elapsed_ms.saturating_sub(started), 2500);
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
    }

    #[test]
    fn usage_events_update_counters() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::Usage {
            input_tokens: 1200,
            output_tokens: 300,
            cost_micros: 30000,
        }));
        assert_eq!(state.input_tokens, 1200);
        assert_eq!(state.output_tokens, 300);
        assert_eq!(state.tokens(), 1500);
        assert_eq!(state.cost_micros, 30000);
    }

    #[test]
    fn resize_event_stores_size_and_relayouts_panes() {
        let mut state = TuiState::new();
        assert_eq!(state.terminal_size, (0, 0));
        state.apply(Event::Resize(120, 40));
        assert_eq!(state.terminal_size, (120, 40));
        assert!(state.pane_rects.is_none());
        state.update_layout(Rect::new(0, 0, 120, 40));
        state.apply(Event::Resize(70, 20));
        assert_eq!(state.terminal_size, (70, 20));
        let rects = state.pane_rects.unwrap();
        assert_eq!(rects.status_bar.y, 19);
        assert_eq!(rects.status_bar.height, 1);
        assert_eq!(rects.transcript.width, 70);
        state.apply(Event::Resize(0, 0));
        assert_eq!(state.terminal_size, (1, 1));
    }

    #[test]
    fn mouse_click_focuses_panes_and_switches_sidebar_tabs() {
        let mut state = TuiState::new();
        state.sidebar_open = true;
        state.update_layout(Rect::new(0, 0, 120, 40));
        let rects = state.pane_rects.unwrap();
        let sidebar = rects.sidebar.unwrap();
        state.apply(mouse(
            MouseEventKind::Down(MouseButton::Left),
            sidebar.x + 2,
            sidebar.y + 2,
        ));
        assert_eq!(state.tab, SideTab::Files);
        state.apply(mouse(
            MouseEventKind::Down(MouseButton::Left),
            sidebar.x + 1 + (sidebar.width - 2) / 3,
            sidebar.y + 2,
        ));
        assert_eq!(state.tab, SideTab::Todo);
        state.apply(mouse(
            MouseEventKind::Down(MouseButton::Left),
            rects.composer.x + 1,
            rects.composer.y,
        ));
        assert_eq!(state.focus, Focus::Composer);
        state.apply(mouse(
            MouseEventKind::Down(MouseButton::Left),
            rects.transcript.x + 2,
            rects.transcript.y + 2,
        ));
        assert_eq!(state.focus, Focus::Transcript);
    }

    #[test]
    fn mouse_drag_resizes_sidebar_and_marks_prefs_dirty() {
        let mut state = TuiState::new();
        state.sidebar_open = true;
        state.update_layout(Rect::new(0, 0, 120, 40));
        let rects = state.pane_rects.unwrap();
        let sidebar = rects.sidebar.unwrap();
        let divider = sidebar.x;
        state.apply(mouse(
            MouseEventKind::Down(MouseButton::Left),
            divider,
            sidebar.y + 5,
        ));
        assert!(state.drag.is_some());
        state.apply(mouse(
            MouseEventKind::Drag(MouseButton::Left),
            divider - 6,
            sidebar.y + 5,
        ));
        assert_eq!(state.sidebar_width, DEFAULT_SIDEBAR_WIDTH + 6);
        assert!(state.prefs_dirty);
        state.apply(mouse(
            MouseEventKind::Up(MouseButton::Left),
            divider - 6,
            sidebar.y + 5,
        ));
        assert!(state.drag.is_none());
    }

    #[test]
    fn mouse_wheel_scrolls_hovered_pane() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        state.update_layout(Rect::new(0, 0, 120, 40));
        let rects = state.pane_rects.unwrap();
        state.apply(mouse(
            MouseEventKind::ScrollUp,
            rects.transcript.x + 2,
            rects.transcript.y + 2,
        ));
        assert_eq!(state.scroll_from_bottom, 3);
        let sidebar = rects.sidebar.unwrap();
        state.apply(mouse(
            MouseEventKind::ScrollDown,
            sidebar.x + 2,
            sidebar.y + 3,
        ));
        assert_eq!(state.sidebar_scroll, 3);
        assert_eq!(state.scroll_from_bottom, 3);
    }

    #[test]
    fn refreshed_diff_resets_sidebar_scroll() {
        let mut state = TuiState::new();
        state.sidebar_scroll = 18;
        state.apply(Event::App(AppEvent::DiffUpdated(vec![DiffLine {
            kind: '+',
            text: "first".to_string(),
        }])));
        assert_eq!(state.sidebar_scroll, 0);
    }

    #[test]
    fn mouse_click_toggles_tool_card_hit() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "read_file".to_string(),
            summary: "x".to_string(),
        }));
        state.update_layout(Rect::new(0, 0, 120, 40));
        state.hits = vec![Hit {
            x: 2,
            y: 4,
            width: 20,
            message: 0,
            part: 0,
            kind: HitKind::Tool,
        }];
        state.apply(mouse(MouseEventKind::Down(MouseButton::Left), 5, 4));
        match &state.messages[0].parts[0] {
            Part::Tool(call) => assert!(call.expanded),
            _ => panic!("expected tool part"),
        }
    }

    #[test]
    fn mouse_disabled_ignores_events() {
        let mut state = TuiState::new();
        state.sidebar_open = true;
        state.update_layout(Rect::new(0, 0, 120, 40));
        state.mouse_enabled = false;
        let rects = state.pane_rects.unwrap();
        let sidebar = rects.sidebar.unwrap();
        state.apply(mouse(
            MouseEventKind::Down(MouseButton::Left),
            sidebar.x + 2,
            sidebar.y + 1,
        ));
        assert_eq!(state.tab, SideTab::Files);
        state.apply(mouse(
            MouseEventKind::ScrollUp,
            rects.transcript.x + 1,
            rects.transcript.y + 1,
        ));
        assert_eq!(state.scroll_from_bottom, 0);
    }

    #[test]
    fn onboarding_walks_provider_key_model_and_emits_save() {
        let mut state = TuiState::new();
        state.set_models(vec![
            ModelOption {
                provider: "anthropic".to_string(),
                id: "claude-sonnet-4-5".to_string(),
            },
            ModelOption {
                provider: "openai".to_string(),
                id: "gpt-5".to_string(),
            },
        ]);
        state.apply(Event::App(AppEvent::OnboardingRequired {
            providers: vec!["anthropic".to_string(), "openai".to_string()],
        }));
        assert!(state.onboarding.is_some());
        state.apply(key(KeyCode::Down));
        state.apply(key(KeyCode::Enter));
        {
            let onboarding = state.onboarding.as_ref().unwrap();
            assert_eq!(onboarding.step, OnboardingStep::ApiKey);
            assert_eq!(onboarding.provider_index, 1);
            assert_eq!(onboarding.models[0].id, "gpt-5");
        }
        typed(&mut state, "sk-test");
        {
            let onboarding = state.onboarding.as_ref().unwrap();
            assert_eq!(onboarding.api_key, "sk-test");
        }
        state.apply(key(KeyCode::Enter));
        {
            let onboarding = state.onboarding.as_ref().unwrap();
            assert_eq!(onboarding.step, OnboardingStep::Model);
        }
        state.apply(key(KeyCode::Enter));
        {
            let onboarding = state.onboarding.as_ref().unwrap();
            assert_eq!(onboarding.step, OnboardingStep::Channel);
        }
        state.apply(key(KeyCode::Down));
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![
                Effect::SaveProvider {
                    provider: "openai".to_string(),
                    api_key: "sk-test".to_string(),
                    model: "gpt-5".to_string(),
                },
                Effect::SaveChannel {
                    channel: "beta".to_string(),
                },
            ]
        );
        assert!(state.onboarding.is_none());
        assert_eq!(state.provider, "openai");
        assert_eq!(state.model, "gpt-5");
    }

    #[test]
    fn onboarding_escape_skips_to_normal_ui() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::OnboardingRequired {
            providers: vec!["anthropic".to_string()],
        }));
        state.apply(key(KeyCode::Esc));
        assert!(state.onboarding.is_none());
        assert!(!state.quit);
    }

    #[test]
    fn settings_shortcut_does_not_fire_while_model_picker_is_open() {
        let mut state = TuiState::new();
        state.model_picker = Some(ModelPicker {
            filter: String::new(),
            selected: 0,
        });
        state.apply(ctrl(','));
        assert!(!state.settings_open);
        assert!(state.model_picker.is_some());
    }

    #[test]
    fn settings_shortcut_stays_closed_under_session_picker_and_palette() {
        let mut state = TuiState::new();
        state.session_picker = Some(SessionPicker {
            selected: 0,
            confirm_delete: false,
        });
        state.apply(ctrl(','));
        assert!(!state.settings_open);
        assert!(state.session_picker.is_some());
        state.session_picker = None;
        typed(&mut state, "/");
        assert!(state.palette_active());
        state.apply(ctrl(','));
        assert!(!state.settings_open);
        assert!(state.palette_active());
    }

    #[test]
    fn settings_overlay_cycles_theme_and_toggles_options() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(ctrl(','));
        assert!(state.settings_open);
        let effects = state.apply(key(KeyCode::Right));
        assert_eq!(
            effects,
            vec![Effect::SaveTheme {
                theme: "dark".to_string()
            }]
        );
        assert_eq!(state.theme.name, "dark");
        state.apply(key(KeyCode::Down));
        state.apply(key(KeyCode::Enter));
        assert!(!state.mouse_enabled);
        state.apply(key(KeyCode::Down));
        state.apply(key(KeyCode::Enter));
        assert!(state.reduced_motion);
        state.apply(key(KeyCode::Esc));
        assert!(!state.settings_open);
    }

    #[test]
    fn theme_picker_previews_live_and_commits_or_cancels() {
        let mut state = TuiState::new();
        state.set_theme("forest");
        typed(&mut state, "/theme picker");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        let picker = state.theme_picker.as_ref().expect("theme picker");
        assert_eq!(picker.names[picker.selected], "forest");
        assert_eq!(state.theme_name, "forest");
        state.apply(key(KeyCode::Down));
        let preview = state.theme_name.clone();
        assert_ne!(preview, "forest");
        assert_eq!(state.theme, crate::theme::theme_by_name(&preview));
        let effects = state.apply(key(KeyCode::Enter));
        assert!(state.theme_picker.is_none());
        assert!(matches!(
            effects.as_slice(),
            [Effect::SaveTheme { theme }] if *theme == preview
        ));
        typed(&mut state, "/theme picker");
        state.apply(key(KeyCode::Enter));
        let committed = state.theme;
        state.apply(key(KeyCode::Up));
        assert_ne!(state.theme, committed);
        state.apply(key(KeyCode::Esc));
        assert!(state.theme_picker.is_none());
        assert_eq!(state.theme, committed);
    }

    #[test]
    fn theme_editor_edits_tokens_with_live_preview_and_cancel_restores() {
        let mut state = TuiState::new();
        state.set_theme("forest");
        let forest = state.theme;
        typed(&mut state, "/theme editor");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        let overlay = state.theme_editor.as_ref().expect("theme editor");
        assert_eq!(overlay.name, "custom");
        assert_eq!(overlay.draft, forest);
        assert_eq!(overlay.selected, 0);
        state.apply(key(KeyCode::Down));
        assert_eq!(state.theme_editor.as_ref().unwrap().selected, 1);
        state.apply(key(KeyCode::Up));
        state.apply(key(KeyCode::Up));
        assert_eq!(state.theme_editor.as_ref().unwrap().selected, 0);
        let before = state.theme.accent;
        state.apply(key(KeyCode::Right));
        assert_ne!(state.theme.accent, before);
        assert_eq!(
            state.theme.accent,
            state.theme_editor.as_ref().unwrap().draft.accent
        );
        state.apply(key(KeyCode::Enter));
        for ch in "#112233".chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
        state.apply(key(KeyCode::Enter));
        assert_eq!(
            state.theme.accent,
            crate::canvas::Color::Rgb(0x11, 0x22, 0x33)
        );
        state.apply(key(KeyCode::Enter));
        state.apply(key(KeyCode::Char('z')));
        state.apply(key(KeyCode::Enter));
        assert!(state
            .theme_editor
            .as_ref()
            .unwrap()
            .message
            .as_deref()
            .unwrap_or("")
            .contains("not a hex colour"));
        state.apply(key(KeyCode::Esc));
        assert!(state.theme_editor.is_some());
        state.apply(key(KeyCode::Char('r')));
        assert_eq!(state.theme_editor.as_ref().unwrap().draft, forest);
        state.apply(key(KeyCode::Esc));
        assert!(state.theme_editor.is_none());
        assert_eq!(state.theme.accent, forest.accent);
        assert_eq!(state.theme_name, "forest");
    }

    #[test]
    fn theme_editor_names_and_saves_a_custom_theme_file() {
        let root = std::env::temp_dir().join(format!("tipple-theme-editor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut state = TuiState::new();
        typed(&mut state, "/theme editor");
        state.apply(key(KeyCode::Enter));
        state.theme_editor.as_mut().unwrap().dir = root.clone();
        state.apply(key(KeyCode::Char('n')));
        for ch in "Aurora!".chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
        state.apply(key(KeyCode::Enter));
        assert!(state
            .theme_editor
            .as_ref()
            .unwrap()
            .message
            .as_deref()
            .unwrap_or("")
            .contains("letters, digits"));
        state.apply(key(KeyCode::Esc));
        state.apply(key(KeyCode::Char('n')));
        for _ in 0.."custom".len() {
            state.apply(key(KeyCode::Backspace));
        }
        for ch in "Aurora".chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
        state.apply(key(KeyCode::Enter));
        assert_eq!(state.theme_editor.as_ref().unwrap().name, "aurora");
        state.apply(key(KeyCode::Down));
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        for ch in "#7fd1ff".chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
        state.apply(key(KeyCode::Enter));
        let effects = state.apply(key(KeyCode::Char('s')));
        assert_eq!(
            effects,
            vec![Effect::SaveTheme {
                theme: "aurora".to_string()
            }]
        );
        assert!(state.theme_editor.is_none());
        let path = root.join("aurora.toml");
        let saved = std::fs::read_to_string(&path).expect("saved theme file");
        assert!(saved.contains("shimmer_base = \"#7fd1ff\""));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn images_command_previews_attached_png_and_closes_on_escape() {
        let root = std::env::temp_dir().join(format!("tipple-images-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut png = vec![0u8; 24];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[12..16].copy_from_slice(b"IHDR");
        png[16..20].copy_from_slice(&640u32.to_be_bytes());
        png[20..24].copy_from_slice(&480u32.to_be_bytes());
        let path = root.join("shot.png");
        std::fs::write(&path, &png).unwrap();
        std::fs::write(root.join("clip.gif"), b"GIF89a").unwrap();
        let mut state = TuiState::new();
        state.cwd = root.display().to_string();
        state.image_protocol = crate::canvas::ImageProtocol::Kitty;
        state.execute_command("/images");
        assert!(state.image_overlay.is_none());
        assert!(state
            .messages
            .last()
            .unwrap()
            .text()
            .contains("no image attached"));
        state.input = "@shot.png".to_string();
        state.execute_command("/images");
        let overlay = state.image_overlay.as_ref().expect("overlay");
        assert_eq!(overlay.name, "shot.png");
        assert_eq!(overlay.width, 640);
        assert_eq!(overlay.height, 480);
        assert_eq!(overlay.bytes, 24);
        state.apply(key(KeyCode::Esc));
        assert!(state.image_overlay.is_none());
        state.input = "@clip.gif".to_string();
        state.execute_command("/images");
        assert!(state.image_overlay.is_none());
        assert!(state
            .messages
            .last()
            .unwrap()
            .text()
            .contains("only PNG images"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn images_command_reports_unsupported_terminals() {
        let mut state = TuiState::new();
        state.image_protocol = crate::canvas::ImageProtocol::Off;
        state.execute_command("/images");
        assert!(state.image_overlay.is_none());
        assert!(state
            .messages
            .last()
            .unwrap()
            .text()
            .contains("kitty or sixel terminal"));
    }

    #[test]
    fn language_command_switches_interface_language() {
        let mut state = TuiState::new();
        state.language = crate::i18n::Language::En;
        state.execute_command("/language es");
        assert_eq!(state.language, crate::i18n::Language::Es);
        assert_eq!(state.info.as_deref(), Some("idioma: es (Español)"));
        state.execute_command("/language");
        assert_eq!(state.info.as_deref(), Some("idioma: es (Español)"));
        state.execute_command("/language klingon");
        assert!(state
            .messages
            .last()
            .unwrap()
            .text()
            .contains("idioma desconocido"));
        state.execute_command("/language en");
        assert_eq!(state.language, crate::i18n::Language::En);
        assert_eq!(state.info.as_deref(), Some("language: en (English)"));
        assert_eq!(state.language.t("status.idle"), "idle");
    }

    #[test]
    fn screen_reader_mode_sets_high_contrast_and_announces_state() {
        let mut state = TuiState::new();
        state.screen_reader = false;
        state.reduced_motion = false;
        state.no_color = false;
        state.language = crate::i18n::Language::En;
        state.set_theme("forest");
        state.execute_command("/screen-reader");
        assert!(state.screen_reader);
        assert!(state.reduced_motion);
        assert_eq!(state.theme_name, "high-contrast");
        assert_eq!(state.terminal_title(), "Tipple · idle");
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("hi".to_string())));
        assert_eq!(state.terminal_title(), "Tipple · streaming");
        state.apply(Event::App(AppEvent::MessageCompleted));
        assert_eq!(
            state.take_completion_notice().as_deref(),
            Some("Reply ready")
        );
        assert_eq!(state.terminal_title(), "Tipple · idle");
        state.execute_command("/screen-reader");
        assert!(!state.screen_reader);
        assert_eq!(state.theme_name, "high-contrast");
    }

    #[test]
    fn no_color_mode_renders_monochrome_theme_tokens() {
        let mut state = TuiState::new();
        state.no_color = true;
        state.set_theme("forest");
        assert_eq!(state.theme_name, "forest");
        assert_eq!(state.theme.accent, crate::canvas::Color::Default);
        assert_eq!(state.theme.background, crate::canvas::Color::Default);
        state.no_color = false;
        state.set_theme("forest");
        assert_ne!(state.theme.accent, crate::canvas::Color::Default);
    }

    #[test]
    fn palette_lists_theme_editor_action() {
        let state = TuiState::new();
        let items = state.command_palette_items();
        let editor = items
            .iter()
            .find(|item| item.id == "cmd:/theme editor")
            .expect("theme editor palette item");
        assert_eq!(editor.title, "Edit theme");
    }

    #[test]
    fn new_tabs_have_readable_titles_and_ellipsis() {
        let mut state = TuiState::new();
        state.open_new_tab();
        let labels = state.tab_labels();
        assert!(labels.iter().any(|(label, _, _)| label == "New session"));
        state.messages.push(Message::new(
            Role::User,
            "a very long first prompt that will be shortened",
        ));
        let labels = state.tab_labels();
        assert!(labels.iter().any(|(label, _, _)| label.ends_with('…')));
    }

    #[test]
    fn leader_chords_open_model_sessions_and_sidebar() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('x'),
            crossterm::event::KeyModifiers::CONTROL,
        )));
        assert!(state.leader_pending);
        state.apply(key(KeyCode::Char('m')));
        assert!(state.model_picker.is_some());
        state.model_picker = None;
        state.apply(Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('x'),
            crossterm::event::KeyModifiers::CONTROL,
        )));
        let before = state.sidebar_open;
        state.apply(key(KeyCode::Char('b')));
        assert_ne!(state.sidebar_open, before);
    }

    #[test]
    fn session_picker_delete_requires_confirmation() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![SessionEntry {
            id: "abc".to_string(),
            title: None,
            model: "m".to_string(),
            messages: 2,
            updated_at: 10,
            tags: Vec::new(),
            pinned: false,
            folder: None,
        }])));
        state.session_picker = Some(SessionPicker {
            selected: 1,
            confirm_delete: false,
        });
        state.apply(key(KeyCode::Char('d')));
        assert!(state.session_picker.as_ref().unwrap().confirm_delete);
        state.apply(key(KeyCode::Char('x')));
        assert!(!state.session_picker.as_ref().unwrap().confirm_delete);
        state.apply(key(KeyCode::Char('d')));
        let effects = state.apply(key(KeyCode::Char('y')));
        assert_eq!(effects, vec![Effect::DeleteSession("abc".to_string())]);
        state.session_picker = Some(SessionPicker {
            selected: 0,
            confirm_delete: false,
        });
        let effects = state.apply(key(KeyCode::Char('n')));
        assert_eq!(effects, vec![Effect::NewSession]);
        assert!(state.session_picker.is_none());
    }

    #[test]
    fn find_mode_accumulates_query_and_navigates_matches() {
        let mut state = TuiState::new();
        state.apply(ctrl('f'));
        assert!(state.find.is_some());
        assert_eq!(state.focus, Focus::Transcript);
        typed(&mut state, "needle");
        assert_eq!(state.find.as_ref().unwrap().query, "needle");
        state.set_find_matches(vec![3, 8, 12]);
        state.apply(key(KeyCode::Enter));
        assert!(!state.find.as_ref().unwrap().active);
        assert_eq!(state.find_selected_line(), Some(3));
        state.apply(key(KeyCode::Char('n')));
        assert_eq!(state.find.as_ref().unwrap().index, 1);
        assert_eq!(state.find_selected_line(), Some(8));
        state.apply(key(KeyCode::Char('N')));
        assert_eq!(state.find.as_ref().unwrap().index, 0);
        state.apply(key(KeyCode::Backspace));
        assert!(state.find.as_ref().unwrap().active);
        assert_eq!(state.find.as_ref().unwrap().query, "needl");
        state.apply(key(KeyCode::Esc));
        assert!(state.find.is_none());
        assert!(state.find_matches.is_empty());
    }

    #[test]
    fn visual_mode_selects_blocks_and_copies_via_clipboard() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("first block".to_string())));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "read".to_string(),
            summary: "x".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallProgress(
            "tool output".to_string(),
        )));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
        state.apply(Event::App(AppEvent::Delta("second block".to_string())));
        let blocks = state.copy_blocks();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[1].label, "tool:read");
        state.apply(key(KeyCode::Tab));
        state.apply(key(KeyCode::Char('v')));
        assert!(state.visual.is_some());
        state.apply(key(KeyCode::Char('k')));
        state.apply(key(KeyCode::Char('y')));
        assert!(state.visual.is_none());
        let copied = state.take_clipboard().unwrap();
        assert!(copied.contains("tool output"));
        assert!(copied.contains("second block"));
        assert_eq!(state.take_clipboard(), None);
    }

    #[test]
    fn visual_mode_forks_the_highlighted_message_into_a_new_tab() {
        let mut state = TuiState::new();
        state.session_id = "parent".to_string();
        state
            .messages
            .push(Message::new(Role::User, "first prompt"));
        state
            .messages
            .push(Message::new(Role::Assistant, "first answer"));
        state
            .messages
            .push(Message::new(Role::Assistant, "second answer"));
        state.apply(key(KeyCode::Tab));
        state.apply(key(KeyCode::Char('v')));
        state.apply(key(KeyCode::Char('k')));
        assert_eq!(state.visual.as_ref().unwrap().cursor, 1);
        let effects = state.apply(key(KeyCode::Char('f')));
        assert_eq!(
            effects,
            vec![Effect::ForkSessionAt {
                user_messages: 1,
                from_user: false,
                label: None
            }]
        );
        assert!(state.visual.is_none());
        assert_eq!(state.session_tabs.len(), 2);
        assert_eq!(state.active_tab, 1);
        assert_eq!(state.session_tabs[0].session_id, "parent");
    }

    #[test]
    fn visual_mode_forks_from_the_highlighted_prompt() {
        let mut state = TuiState::new();
        state.session_id = "parent".to_string();
        state
            .messages
            .push(Message::new(Role::User, "first prompt"));
        state
            .messages
            .push(Message::new(Role::Assistant, "first answer"));
        state
            .messages
            .push(Message::new(Role::User, "second prompt"));
        state
            .messages
            .push(Message::new(Role::Assistant, "second answer"));
        state.apply(key(KeyCode::Tab));
        state.apply(key(KeyCode::Char('v')));
        state.apply(key(KeyCode::Char('k')));
        state.apply(key(KeyCode::Char('k')));
        assert_eq!(state.visual.as_ref().unwrap().cursor, 2);
        let effects = state.apply(key(KeyCode::Char('f')));
        assert_eq!(
            effects,
            vec![Effect::ForkSessionAt {
                user_messages: 2,
                from_user: true,
                label: None
            }]
        );
    }

    #[test]
    fn session_picker_pin_tag_and_folder_edits_emit_effects() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![SessionEntry {
            id: "s1".to_string(),
            title: Some("Fix".to_string()),
            model: "m".to_string(),
            messages: 1,
            updated_at: 10,
            tags: vec!["bug".to_string()],
            pinned: false,
            folder: None,
        }])));
        state.session_picker = Some(SessionPicker {
            selected: 1,
            confirm_delete: false,
        });
        let effects = state.apply(key(KeyCode::Char('p')));
        assert_eq!(
            effects,
            vec![Effect::SetSessionPinned {
                id: "s1".to_string(),
                pinned: true
            }]
        );
        assert!(state.sessions[0].pinned);
        state.apply(key(KeyCode::Char('t')));
        assert_eq!(state.session_tagging.as_deref(), Some("bug"));
        typed(&mut state, " shell");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::SetSessionTags {
                id: "s1".to_string(),
                tags: vec!["bug".to_string(), "shell".to_string()]
            }]
        );
        state.apply(key(KeyCode::Char('f')));
        typed(&mut state, "release");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::SetSessionFolder {
                id: "s1".to_string(),
                folder: Some("release".to_string())
            }]
        );
        assert_eq!(state.sessions[0].folder.as_deref(), Some("release"));
    }

    #[test]
    fn background_tab_keeps_its_second_opinion_prompt() {
        let mut state = TuiState::new();
        state.open_new_tab();
        let background_id = state.session_tabs[1].id;
        state.switch_tab(0);
        state.apply_tab_event(
            background_id,
            AppEvent::SecondOpinionRequested {
                request_id: 4,
                report: tipple_loop::SecondOpinionReport {
                    provider: "mock".to_string(),
                    model: "reviewer-1".to_string(),
                    summary: "Found an issue".to_string(),
                    findings: Vec::new(),
                    blocking: true,
                    warnings: Vec::new(),
                },
            },
        );
        state.switch_tab(1);
        assert!(state.second_opinion.is_some());
    }

    #[test]
    fn pending_review_and_second_opinion_do_not_follow_into_a_new_tab() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::ReviewRequested {
            request_id: 9,
            change: tipple_tools::PendingChange {
                tool: "write".to_string(),
                path: "a.txt".to_string(),
                full_path: "/tmp/a.txt".to_string(),
                old_content: "a\n".to_string(),
                new_content: "b\n".to_string(),
                hunks: Vec::new(),
            },
        }));
        state.apply(Event::App(AppEvent::SecondOpinionRequested {
            request_id: 4,
            report: tipple_loop::SecondOpinionReport {
                provider: "mock".to_string(),
                model: "reviewer-1".to_string(),
                summary: "Found an issue".to_string(),
                findings: Vec::new(),
                blocking: true,
                warnings: Vec::new(),
            },
        }));
        state.open_new_tab();
        assert!(state.review.is_none());
        assert!(state.second_opinion.is_none());
        state.switch_tab(0);
        assert!(state.review.is_some());
        assert!(state.second_opinion.is_some());
    }

    #[test]
    fn transcript_bookmarks_toggle_and_jump() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("first reply".to_string())));
        state.apply(Event::App(AppEvent::MessageCompleted));
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("second reply".to_string())));
        state.apply(Event::App(AppEvent::MessageCompleted));
        state.apply(key(KeyCode::Tab));
        let effects = state.apply(key(KeyCode::Char('b')));
        assert!(matches!(
            effects.first(),
            Some(Effect::AddBookmark { message_index, label })
                if *message_index == 1 && label.contains("second reply")
        ));
        assert_eq!(state.bookmarks, vec![1]);
        let effects = state.apply(key(KeyCode::Char('B')));
        assert!(effects.is_empty());
        assert_eq!(state.jump_target, Some(1));
        let effects = state.apply(key(KeyCode::Char('b')));
        assert_eq!(effects, vec![Effect::RemoveBookmark { message_index: 1 }]);
        assert!(state.bookmarks.is_empty());
    }

    #[test]
    fn bookmarks_stay_with_their_tab_across_switches() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("first reply".to_string())));
        state.apply(Event::App(AppEvent::MessageCompleted));
        state.apply(key(KeyCode::Tab));
        state.apply(key(KeyCode::Char('b')));
        assert_eq!(state.bookmarks, vec![0]);
        state.open_new_tab();
        assert!(state.bookmarks.is_empty());
        state.switch_tab(0);
        assert_eq!(state.bookmarks, vec![0]);
    }

    #[test]
    fn explain_prompt_fences_text_and_keeps_existing_blocks() {
        assert_eq!(
            explain_prompt("ls -la"),
            "Explain this:\n\n```\nls -la\n```"
        );
        assert_eq!(
            explain_prompt("```sh\nls\n```"),
            "Explain this:\n\n```sh\nls\n```"
        );
        assert!(explain_prompt("a\n```\nb").contains("~~~~"));
    }

    #[test]
    fn explain_hotkey_submits_prompt_for_draft() {
        let mut state = TuiState::new();
        typed(&mut state, "systemctl status nginx");
        let hotkey = Event::Key(KeyEvent::new(
            KeyCode::Char('E'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        let effects = state.apply(hotkey);
        assert!(matches!(
            effects.first(),
            Some(Effect::Submit(text))
                if text.contains("Explain this") && text.contains("systemctl status nginx")
        ));
        assert_eq!(state.input, "");
        assert!(state.is_streaming());
    }

    #[test]
    fn explain_in_visual_mode_uses_selected_blocks() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("first block".to_string())));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "shell".to_string(),
            summary: "ls -la".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallProgress("ls -la".to_string())));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
        state.apply(Event::App(AppEvent::MessageCompleted));
        state.apply(key(KeyCode::Tab));
        state.apply(key(KeyCode::Char('v')));
        state.apply(key(KeyCode::Char('k')));
        let effects = state.apply(key(KeyCode::Char('e')));
        assert!(state.visual.is_none());
        assert!(matches!(
            effects.first(),
            Some(Effect::Submit(text)) if text.contains("first block") && text.contains("ls -la")
        ));
    }

    #[test]
    fn explain_without_selection_falls_back_to_last_tool_command() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "shell".to_string(),
            summary: "cargo build".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallProgress("ok".to_string())));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
        state.apply(Event::App(AppEvent::MessageCompleted));
        let effects = state.apply(Event::Key(KeyEvent::new(
            KeyCode::Char('E'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        )));
        assert!(matches!(
            effects.first(),
            Some(Effect::Submit(text)) if text.contains("cargo build")
        ));
    }

    #[test]
    fn explain_slash_command_uses_argument_or_context() {
        let mut state = TuiState::new();
        typed(&mut state, "/explain git rebase --onto");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(matches!(
            effects.first(),
            Some(Effect::Submit(text)) if text.contains("git rebase --onto")
        ));
    }

    #[test]
    fn copy_last_code_block_extracts_fenced_content() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta(
            "intro\n```rust\nlet x = 1;\nlet y = 2;\n```\noutro".to_string(),
        )));
        state.apply(key(KeyCode::Tab));
        state.apply(key(KeyCode::Char('c')));
        assert_eq!(
            state.take_clipboard().as_deref(),
            Some("let x = 1;\nlet y = 2;")
        );
    }

    #[test]
    fn palette_find_command_opens_find_bar() {
        let mut state = TuiState::new();
        typed(&mut state, "/find");
        state.apply(key(KeyCode::Enter));
        assert!(state.find.is_some());
    }

    #[test]
    fn model_fallback_updates_model_and_adds_notice() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::ModelFallback {
            from: "claude-sonnet".to_string(),
            to: "claude-haiku".to_string(),
            reason: "overloaded".to_string(),
        }));
        assert_eq!(state.model, "claude-haiku");
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].role, Role::Divider);
        assert!(state.messages[0]
            .text()
            .contains("claude-sonnet → claude-haiku"));
        assert!(state.messages[0].text().contains("overloaded"));
    }

    #[test]
    fn hook_denied_adds_a_transcript_line() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::HookDenied {
            tool: "write".to_string(),
            reason: "blocked by policy".to_string(),
        }));
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].role, Role::System);
        assert_eq!(
            state.messages[0].text(),
            "hook denied write: blocked by policy"
        );
    }

    #[test]
    fn hooks_loaded_sets_the_settings_indicator() {
        let mut state = TuiState::new();
        assert_eq!(state.hooks_count, 0);
        state.apply(Event::App(AppEvent::HooksLoaded(2)));
        assert_eq!(state.hooks_count, 2);
    }

    #[test]
    fn session_titles_show_up_and_can_be_renamed_from_the_picker() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![SessionEntry {
            id: "abc".to_string(),
            title: Some("Fix compile".to_string()),
            model: "m".to_string(),
            messages: 2,
            updated_at: 10,
            tags: Vec::new(),
            pinned: false,
            folder: None,
        }])));
        state.session_id = "abc".to_string();
        assert_eq!(state.session_title().as_deref(), Some("Fix compile"));
        state.apply(Event::App(AppEvent::SessionTitleChanged {
            id: "abc".to_string(),
            title: "Build green".to_string(),
        }));
        assert_eq!(state.session_title().as_deref(), Some("Build green"));

        state.session_picker = Some(SessionPicker {
            selected: 1,
            confirm_delete: false,
        });
        state.apply(key(KeyCode::Char('r')));
        assert_eq!(state.session_rename.as_deref(), Some("Build green"));
        for ch in " v2".chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::RenameSession {
                id: "abc".to_string(),
                title: "Build green v2".to_string(),
            }]
        );
        assert!(state.session_rename.is_none());
        assert_eq!(state.session_title().as_deref(), Some("Build green v2"));
    }

    #[test]
    fn session_rename_esc_cancels_without_effect() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![SessionEntry {
            id: "abc".to_string(),
            title: None,
            model: "m".to_string(),
            messages: 2,
            updated_at: 10,
            tags: Vec::new(),
            pinned: false,
            folder: None,
        }])));
        state.session_picker = Some(SessionPicker {
            selected: 1,
            confirm_delete: false,
        });
        state.apply(key(KeyCode::Char('r')));
        state.apply(key(KeyCode::Char('x')));
        let effects = state.apply(key(KeyCode::Esc));
        assert!(effects.is_empty());
        assert!(state.session_rename.is_none());
        assert!(state.sessions[0].title.is_none());
    }

    #[test]
    fn agent_command_switches_modes_and_reports_unknown_names() {
        let mut state = TuiState::new();
        assert_eq!(state.agent, "general");
        typed(&mut state, "/agent plan");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::SetAgent("plan".to_string())]);
        assert_eq!(state.agent, "plan");
        state.apply(Event::App(AppEvent::PermissionMode("plan".to_string())));
        assert_eq!(state.permission_mode, "plan");

        typed(&mut state, "/agent nope");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert_eq!(state.agent, "plan");
        assert!(state
            .messages
            .last()
            .unwrap()
            .text()
            .contains("unknown agent: nope"));

        typed(&mut state, "/agent");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state
            .messages
            .last()
            .unwrap()
            .text()
            .contains("general, plan, explore"));
    }

    #[test]
    fn ctrl_g_cycles_agent_modes() {
        let mut state = TuiState::new();
        let ctrl_g = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        assert_eq!(
            state.apply(Event::Key(ctrl_g)),
            vec![Effect::SetAgent("plan".to_string())]
        );
        assert_eq!(state.agent, "plan");
        assert_eq!(
            state.apply(Event::Key(ctrl_g)),
            vec![Effect::SetAgent("explore".to_string())]
        );
        assert_eq!(state.agent, "explore");
        assert_eq!(
            state.apply(Event::Key(ctrl_g)),
            vec![Effect::SetAgent("testgen".to_string())]
        );
        assert_eq!(state.agent, "testgen");
        assert_eq!(
            state.apply(Event::Key(ctrl_g)),
            vec![Effect::SetAgent("general".to_string())]
        );
    }

    #[test]
    fn custom_agents_join_the_cycle_and_are_selectable() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::AgentsLoaded(vec![
            ("general".to_string(), "Full".to_string()),
            ("plan".to_string(), "Plan".to_string()),
            ("explore".to_string(), "Explore".to_string()),
            ("reviewer".to_string(), "Reviews diffs".to_string()),
        ])));
        assert_eq!(state.agents.len(), 4);
        typed(&mut state, "/agent reviewer");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::SetAgent("reviewer".to_string())]);
        assert_eq!(state.agent, "reviewer");
        assert_eq!(
            state.cycle_agent(),
            vec![Effect::SetAgent("general".to_string())]
        );
    }

    #[test]
    fn compact_command_emits_compact_effect() {
        let mut state = TuiState::new();
        typed(&mut state, "/compact");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::Compact]);
        assert_eq!(state.input, "");

        typed(&mut state, "/compact preview");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::CompactPreview]);
        assert_eq!(state.input, "");

        typed(&mut state, "/compact goal: ship the rename");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::CompactWithSummary(
                "goal: ship the rename".to_string()
            )]
        );
        assert_eq!(state.input, "");
    }

    #[test]
    fn git_context_populates_status_fields_and_short_cwd() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::GitContext {
            cwd: "/home/dev/projects/tippletree/part/tui".to_string(),
            branch: Some("agent2/polish-perf".to_string()),
            dirty: 3,
        }));
        assert_eq!(state.git_branch.as_deref(), Some("agent2/polish-perf"));
        assert_eq!(state.git_dirty, 3);
        assert_eq!(state.cwd_label(), "part/tui");
        assert_eq!(super::short_path("/home/dev"), "/home/dev");
    }

    #[test]
    fn pr_command_emits_create_pr_effect() {
        let mut state = TuiState::new();
        typed(&mut state, "/pr add cache tests");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::CreatePr {
                title: Some("add cache tests".to_string())
            }]
        );
        typed(&mut state, "/pr");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::CreatePr { title: None }]);
    }

    #[test]
    fn pr_review_command_emits_review_pr_effect() {
        let mut state = TuiState::new();
        typed(&mut state, "/pr review 42");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::ReviewPr {
                number: 42,
                apply: false
            }]
        );
        typed(&mut state, "/pr review #7 --apply");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::ReviewPr {
                number: 7,
                apply: true
            }]
        );
        typed(&mut state, "/pr review");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state
            .info
            .as_deref()
            .unwrap_or_default()
            .contains("/pr review"));
    }

    #[test]
    fn ci_watch_command_emits_watch_ci_effect() {
        let mut state = TuiState::new();
        typed(&mut state, "/ci watch 42 --once --no-fix");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::WatchCi {
                number: 42,
                once: true,
                fix: false
            }]
        );
        typed(&mut state, "/ci watch 9");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::WatchCi {
                number: 9,
                once: false,
                fix: true
            }]
        );
        typed(&mut state, "/ci");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state
            .info
            .as_deref()
            .unwrap_or_default()
            .contains("/ci watch"));
    }

    #[test]
    fn ci_watch_events_update_status_indicator() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::CiWatchStatus(Some(
            "PR #42 running".to_string(),
        ))));
        assert_eq!(state.ci_watch.as_deref(), Some("PR #42 running"));
        state.apply(Event::App(AppEvent::CiWatchFinished(
            "PR #42 CI: success".to_string(),
        )));
        assert!(state.ci_watch.is_none());
        assert!(state
            .messages
            .iter()
            .any(|message| message.text().contains("PR #42 CI: success")));
    }

    #[test]
    fn commit_command_emits_commit_command_effect() {
        let mut state = TuiState::new();
        typed(&mut state, "/commit");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::CommitCommand(String::new())]);
        typed(&mut state, "/commit --all fix parser");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::CommitCommand("--all fix parser".to_string())]
        );
    }

    #[test]
    fn audit_command_emits_audit_command_effect() {
        let mut state = TuiState::new();
        typed(&mut state, "/audit");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::AuditCommand(String::new())]);
        typed(&mut state, "/audit --fix");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::AuditCommand("--fix".to_string())]);
    }

    #[test]
    fn issue_command_emits_issue_command_effect() {
        let mut state = TuiState::new();
        typed(&mut state, "/issue 42");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::IssueCommand("42".to_string())]);
        typed(&mut state, "/issue list cache");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::IssueCommand("list cache".to_string())]
        );
        typed(&mut state, "/issue");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        state.apply(Event::App(AppEvent::IssueLoaded {
            text: "#42 Fix parser".to_string(),
        }));
        assert!(state
            .messages
            .iter()
            .any(|message| message.text().contains("Fix parser")));
    }

    #[test]
    fn pr_created_event_stores_link_and_reports() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::PrCreated {
            url: Some("https://github.com/acme/demo/pull/3".to_string()),
            branch: "tipple/add".to_string(),
            summary: "pull request created: https://github.com/acme/demo/pull/3".to_string(),
        }));
        assert_eq!(
            state.last_pr.as_deref(),
            Some("https://github.com/acme/demo/pull/3")
        );
        assert!(state
            .messages
            .iter()
            .any(|message| message.text().contains("pull/3")));
    }

    #[test]
    fn diff_command_opens_the_diff_panel_and_refreshes() {
        let mut state = TuiState::new();
        assert_eq!(state.tab, SideTab::Files);
        assert!(!state.sidebar_open);
        typed(&mut state, "/diff");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::RefreshWorkspace]);
        assert_eq!(state.tab, SideTab::Diff);
        assert!(state.sidebar_open);
        assert_eq!(state.input, "");
    }

    #[test]
    fn git_command_opens_the_git_panel_and_emits_action() {
        let mut state = TuiState::new();
        typed(&mut state, "/git stage src/lib.rs");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::GitCommand("stage src/lib.rs".to_string())]
        );
        assert_eq!(state.tab, SideTab::Git);
        assert!(state.sidebar_open);
        assert_eq!(state.input, "");
    }

    #[test]
    fn git_workflow_slash_commands_emit_workflow_effects() {
        for (input, expected) in [
            (
                "/stack create feature-a main",
                "stack create feature-a main",
            ),
            ("/cherry-pick abc123", "cherry-pick abc123"),
            ("/bisect cargo test", "bisect cargo test"),
        ] {
            let mut state = TuiState::new();
            typed(&mut state, input);
            let effects = state.apply(key(KeyCode::Enter));
            assert_eq!(
                effects,
                vec![Effect::GitWorkflowCommand(expected.to_string())]
            );
            assert_eq!(state.tab, SideTab::Git);
            assert!(state.sidebar_open);
            assert_eq!(state.input, "");
        }
    }

    #[test]
    fn git_panel_event_populates_branches_stashes_and_conflicts() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::GitPanel {
            branches: Vec::new(),
            stashes: Vec::new(),
            conflicts: vec!["a.txt".to_string()],
            operation: Some("merge".to_string()),
        }));
        assert_eq!(state.git_conflicts, vec!["a.txt".to_string()]);
        assert_eq!(state.git_operation.as_deref(), Some("merge"));
    }

    #[test]
    fn tool_checkpoint_is_recorded_on_the_latest_tool_card() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "write".to_string(),
            summary: "demo.txt".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCheckpoint(7)));
        match &state.messages[0].parts[0] {
            Part::Tool(call) => assert_eq!(call.checkpoint_id, Some(7)),
            _ => panic!("expected tool part"),
        }
        assert_eq!(state.checkpoints, 1);
        state.apply(Event::App(AppEvent::CheckpointsUpdated(4)));
        assert_eq!(state.checkpoints, 4);
    }

    #[test]
    fn undo_command_and_notice_update_checkpoint_count() {
        let mut state = TuiState::new();
        state.checkpoints = 2;
        typed(&mut state, "/undo");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::UndoLast]);
        state.apply(Event::App(AppEvent::CheckpointsReverted {
            count: 1,
            paths: vec!["/tmp/demo.txt".to_string()],
        }));
        assert_eq!(state.checkpoints, 1);
        let last = state.messages.last().unwrap();
        assert_eq!(last.role, Role::System);
        assert!(last.text().contains("undo · reverted 1 checkpoint"));
        assert!(last.text().contains("/tmp/demo.txt"));
    }

    #[test]
    fn checkpoints_overlay_selects_and_reverts() {
        let mut state = TuiState::new();
        typed(&mut state, "/checkpoints");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::ListCheckpoints]);
        state.apply(Event::App(AppEvent::CheckpointsList(vec![
            CheckpointEntry {
                id: 3,
                tool: "edit".to_string(),
                path: "/tmp/a.rs".to_string(),
                timestamp: 10,
            },
            CheckpointEntry {
                id: 2,
                tool: "write".to_string(),
                path: "/tmp/b.rs".to_string(),
                timestamp: 9,
            },
        ])));
        assert!(state.checkpoints_overlay.is_some());
        state.apply(key(KeyCode::Down));
        assert_eq!(state.checkpoints_overlay.as_ref().unwrap().selected, 1);
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::RevertToCheckpoint(2)]);
        assert!(state.checkpoints_overlay.is_none());

        state.apply(Event::App(AppEvent::CheckpointsList(vec![
            CheckpointEntry {
                id: 1,
                tool: "write".to_string(),
                path: "/tmp/c.rs".to_string(),
                timestamp: 1,
            },
        ])));
        let effects = state.apply(key(KeyCode::Esc));
        assert!(effects.is_empty());
        assert!(state.checkpoints_overlay.is_none());
    }

    #[test]
    fn terminal_title_uses_session_title_or_prompt_snippet() {
        let mut state = TuiState::new();
        assert_eq!(state.terminal_title(), "Tipple");
        let effects = {
            typed(&mut state, "explain the render cache please");
            state.apply(key(KeyCode::Enter))
        };
        assert!(matches!(effects.first(), Some(Effect::Submit(_))));
        let title = state.terminal_title();
        assert!(title.starts_with("Tipple · explain the render cache"));
        assert!(title.chars().count() <= "Tipple · ".chars().count() + 40);
        state.apply(Event::App(AppEvent::SessionTitleChanged {
            id: "abc".to_string(),
            title: "Cache pass".to_string(),
        }));
        state.session_id = "abc".to_string();
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![SessionEntry {
            id: "abc".to_string(),
            title: Some("Cache pass".to_string()),
            model: "m".to_string(),
            messages: 1,
            updated_at: 1,
            tags: Vec::new(),
            pinned: false,
            folder: None,
        }])));
        assert_eq!(state.terminal_title(), "Tipple · Cache pass");
    }

    #[test]
    fn copy_command_and_shortcut_copy_last_assistant_reply() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("final answer text".to_string())));
        typed(&mut state, "/copy");
        state.apply(key(KeyCode::Enter));
        assert_eq!(state.take_clipboard().as_deref(), Some("final answer text"));

        let shortcut = KeyEvent::new(
            KeyCode::Char('Y'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        state.apply(Event::Key(shortcut));
        assert_eq!(state.take_clipboard().as_deref(), Some("final answer text"));
    }

    #[test]
    fn tool_command_expands_tool_output() {
        let mut state = TuiState::new();
        assert!(!state.tools_expanded);
        typed(&mut state, "/tool");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state.tools_expanded);
        assert_eq!(state.focus, Focus::Transcript);
    }

    #[test]
    fn export_command_writes_markdown_transcript() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::User)));
        state.apply(Event::App(AppEvent::Delta("hello there".to_string())));
        state.apply(Event::App(AppEvent::MessageCompleted));
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ReasoningDelta(
            "thinking it over".to_string(),
        )));
        state.apply(Event::App(AppEvent::Delta("Hi!".to_string())));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "read".to_string(),
            summary: "src/lib.rs".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
        let markdown = state.transcript_markdown();
        assert!(markdown.starts_with("# Tipple transcript"));
        assert!(markdown.contains("## User"));
        assert!(markdown.contains("hello there"));
        assert!(markdown.contains("## Assistant"));
        assert!(markdown.contains("Hi!"));
        assert!(markdown.contains("<details><summary>reasoning</summary>"));
        assert!(markdown.contains("- `read` src/lib.rs"));

        let path = std::env::temp_dir().join(format!("tipple-export-{}.md", std::process::id()));
        let _ = std::fs::remove_file(&path);
        typed(&mut state, &format!("/export {}", path.display()));
        state.apply(key(KeyCode::Enter));
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("# Tipple transcript"));
        assert!(written.contains("Hi!"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn completion_notice_fires_for_long_unfocused_turns() {
        let mut state = TuiState::new();
        state.apply(Event::Focus(false));
        typed(&mut state, "do work");
        state.apply(key(KeyCode::Enter));
        state.apply(Event::Tick(2000));
        state.apply(Event::App(AppEvent::MessageCompleted));
        let notice = state.take_completion_notice().expect("expected notice");
        assert!(notice.contains("Tipple finished"));
        assert!(state.take_completion_notice().is_none());

        state.notify = false;
        typed(&mut state, "again");
        state.apply(key(KeyCode::Enter));
        state.apply(Event::Tick(4000));
        state.apply(Event::App(AppEvent::MessageCompleted));
        assert!(state.take_completion_notice().is_none());

        state.notify = true;
        state.apply(Event::Focus(true));
        typed(&mut state, "focused");
        state.apply(key(KeyCode::Enter));
        state.apply(Event::Tick(4000));
        state.apply(Event::App(AppEvent::MessageCompleted));
        assert!(state.take_completion_notice().is_none());
    }

    #[test]
    fn finished_job_notifies_once_when_unfocused() {
        let mut state = TuiState::new();
        state.focused = false;
        let running = JobView {
            id: "job-1".to_string(),
            command: "cargo test".to_string(),
            status: "running".to_string(),
            pid: 42,
            elapsed_ms: 1000,
            running: true,
        };
        state.apply(Event::App(AppEvent::JobsUpdated {
            jobs: vec![running.clone()],
            output: None,
        }));
        assert!(state.take_completion_notice().is_none());
        let mut done = running.clone();
        done.running = false;
        done.status = "exited(0)".to_string();
        state.apply(Event::App(AppEvent::JobsUpdated {
            jobs: vec![done.clone()],
            output: None,
        }));
        let notice = state.take_completion_notice().expect("expected job notice");
        assert!(notice.contains("job-1"));
        assert!(notice.contains("exited(0)"));
        state.apply(Event::App(AppEvent::JobsUpdated {
            jobs: vec![done],
            output: None,
        }));
        assert!(state.take_completion_notice().is_none());
    }

    #[test]
    fn finished_job_is_quiet_when_focused() {
        let mut state = TuiState::new();
        state.focused = true;
        let running = JobView {
            id: "job-2".to_string(),
            command: "cargo build".to_string(),
            status: "running".to_string(),
            pid: 43,
            elapsed_ms: 1000,
            running: true,
        };
        state.apply(Event::App(AppEvent::JobsUpdated {
            jobs: vec![running.clone()],
            output: None,
        }));
        let mut done = running;
        done.running = false;
        done.status = "exited(1)".to_string();
        state.apply(Event::App(AppEvent::JobsUpdated {
            jobs: vec![done],
            output: None,
        }));
        assert!(state.take_completion_notice().is_none());
    }

    #[test]
    fn settings_toggle_notifications() {
        let mut state = TuiState::new();
        assert!(state.notify);
        state.settings_open = true;
        state.settings_selected = 4;
        state.apply(key(KeyCode::Enter));
        assert!(!state.notify);
        assert!(state.prefs_dirty);
        state.apply(key(KeyCode::Enter));
        assert!(state.notify);
    }

    #[test]
    fn settings_toggle_notification_sound() {
        let mut state = TuiState::new();
        assert!(state.notify_sound);
        state.settings_open = true;
        state.settings_selected = 5;
        state.apply(key(KeyCode::Enter));
        assert!(!state.notify_sound);
        assert!(state.prefs_dirty);
        state.apply(key(KeyCode::Right));
        assert!(state.notify_sound);
    }

    #[test]
    fn permission_request_notifies_when_unfocused() {
        let mut state = TuiState::new();
        state.focused = false;
        state.apply(Event::App(AppEvent::PermissionRequested {
            request_id: 1,
            tool: "shell".to_string(),
            input: "{\"command\":\"ls\"}".to_string(),
        }));
        let notice = state.take_completion_notice().expect("expected notice");
        assert!(notice.contains("shell"));
        let mut focused = TuiState::new();
        focused.focused = true;
        focused.apply(Event::App(AppEvent::PermissionRequested {
            request_id: 2,
            tool: "shell".to_string(),
            input: "{\"command\":\"ls\"}".to_string(),
        }));
        assert!(focused.take_completion_notice().is_none());
    }

    #[test]
    fn skill_command_runs_named_skill_and_reports_unknown() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SkillsLoaded(vec![
            ("reviewer".to_string(), "Review a diff".to_string()),
            ("deploy".to_string(), "Ship a release".to_string()),
        ])));
        typed(&mut state, "/skill reviewer");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::RunSkill("reviewer".to_string())]);
        assert_eq!(state.input, "");

        typed(&mut state, "/skill nope");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state
            .messages
            .last()
            .unwrap()
            .text()
            .contains("unknown skill: nope"));
        assert!(state
            .messages
            .last()
            .unwrap()
            .text()
            .contains("reviewer, deploy"));
    }

    #[test]
    fn reloading_models_clamps_the_model_picker_selection() {
        let model = |id: &str| ModelOption {
            provider: "anthropic".to_string(),
            id: id.to_string(),
        };
        let mut state = TuiState::new();
        state.set_models(vec![model("one"), model("two"), model("three")]);
        state.model_picker = Some(ModelPicker {
            filter: String::new(),
            selected: 2,
        });
        state.set_models(vec![model("one")]);
        assert_eq!(state.model_picker.as_ref().unwrap().selected, 0);
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::SwitchModel {
                provider: "anthropic".to_string(),
                model: "one".to_string(),
            }]
        );
    }

    #[test]
    fn skill_picker_closes_when_skills_disappear() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SkillsLoaded(vec![
            ("reviewer".to_string(), "Review a diff".to_string()),
            ("deploy".to_string(), "Ship a release".to_string()),
        ])));
        typed(&mut state, "/skill");
        state.apply(key(KeyCode::Enter));
        assert!(state.skill_picker.is_some());
        state.apply(Event::App(AppEvent::SkillsLoaded(vec![(
            "reviewer".to_string(),
            "Review a diff".to_string(),
        )])));
        assert_eq!(state.skill_picker.as_ref().unwrap().selected, 0);
        state.apply(Event::App(AppEvent::SkillsLoaded(Vec::new())));
        assert!(state.skill_picker.is_none());
    }

    #[test]
    fn skill_picker_filters_and_runs_selection() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SkillsLoaded(vec![
            ("reviewer".to_string(), "Review a diff".to_string()),
            ("deploy".to_string(), "Ship a release".to_string()),
        ])));
        typed(&mut state, "/skill");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state.skill_picker.is_some());
        assert_eq!(state.filtered_skills().len(), 2);

        typed(&mut state, "dep");
        assert_eq!(state.filtered_skills().len(), 1);
        assert_eq!(state.filtered_skills()[0].0, "deploy");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::RunSkill("deploy".to_string())]);
        assert!(state.skill_picker.is_none());

        typed(&mut state, "/skill");
        state.apply(key(KeyCode::Enter));
        assert!(state.skill_picker.is_some());
        state.apply(key(KeyCode::Down));
        state.apply(key(KeyCode::Down));
        assert_eq!(state.skill_picker_index(), 1);
        state.apply(key(KeyCode::Esc));
        assert!(state.skill_picker.is_none());
    }

    #[test]
    fn skill_command_without_skills_reports_how_to_add_them() {
        let mut state = TuiState::new();
        typed(&mut state, "/skill");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state.skill_picker.is_none());
        assert!(state
            .messages
            .last()
            .unwrap()
            .text()
            .contains("no skills loaded"));
    }

    #[test]
    fn session_picker_search_filters_and_resumes_selected_result() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![SessionEntry {
            id: "abc".to_string(),
            title: Some("Cache pass".to_string()),
            model: "m".to_string(),
            messages: 2,
            updated_at: 10,
            tags: Vec::new(),
            pinned: false,
            folder: None,
        }])));
        state.session_picker = Some(SessionPicker {
            selected: 0,
            confirm_delete: false,
        });
        for ch in "cache".chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
        assert_eq!(state.session_search, "cache");
        assert_eq!(
            state.apply(key(KeyCode::Backspace)),
            vec![Effect::SearchSessions("cach".to_string())]
        );
        state.apply(Event::App(AppEvent::SessionSearchResults(vec![
            SessionSearchEntry {
                session_id: "abc".to_string(),
                title: Some("Cache pass".to_string()),
                snippet: "the render cache is warm".to_string(),
                last_used: 10,
                message_index: 0,
            },
            SessionSearchEntry {
                session_id: "def".to_string(),
                title: None,
                snippet: "another cache mention".to_string(),
                last_used: 9,
                message_index: 4,
            },
        ])));
        state.apply(key(KeyCode::Down));
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::ResumeSessionAt {
                id: "def".to_string(),
                message_index: 4,
            }]
        );
        assert!(state.session_picker.is_none());
        assert!(state.session_search.is_empty());
    }

    #[test]
    fn session_picker_search_selection_uses_result_count() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![SessionEntry {
            id: "abc".to_string(),
            title: Some("Cache pass".to_string()),
            model: "m".to_string(),
            messages: 2,
            updated_at: 10,
            tags: Vec::new(),
            pinned: false,
            folder: None,
        }])));
        state.session_picker = Some(SessionPicker {
            selected: 0,
            confirm_delete: false,
        });
        for ch in "cache".chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
        state.apply(Event::App(AppEvent::SessionSearchResults(vec![
            SessionSearchEntry {
                session_id: "abc".to_string(),
                title: Some("Cache pass".to_string()),
                snippet: "first".to_string(),
                last_used: 10,
                message_index: 0,
            },
            SessionSearchEntry {
                session_id: "abc".to_string(),
                title: Some("Cache pass".to_string()),
                snippet: "second".to_string(),
                last_used: 10,
                message_index: 2,
            },
            SessionSearchEntry {
                session_id: "def".to_string(),
                title: None,
                snippet: "third".to_string(),
                last_used: 9,
                message_index: 4,
            },
        ])));
        state.apply(key(KeyCode::Down));
        state.apply(key(KeyCode::Down));
        assert_eq!(state.session_picker_index(), 2);
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::ResumeSessionAt {
                id: "def".to_string(),
                message_index: 4,
            }]
        );
    }

    #[test]
    fn session_switch_preserves_per_session_composer_drafts() {
        let mut state = TuiState::new();
        state.session_id = "alpha".to_string();
        typed(&mut state, "draft alpha");
        state.apply(Event::App(AppEvent::SessionRestored {
            id: "beta".to_string(),
            messages: Vec::new(),
            tokens: 0,
            cost_micros: 0,
        }));
        assert_eq!(state.input, "");
        typed(&mut state, "draft beta");
        state.apply(Event::App(AppEvent::SessionRestored {
            id: "alpha".to_string(),
            messages: Vec::new(),
            tokens: 0,
            cost_micros: 0,
        }));
        assert_eq!(state.input, "draft alpha");
        state.apply(Event::App(AppEvent::SessionRestored {
            id: "beta".to_string(),
            messages: Vec::new(),
            tokens: 0,
            cost_micros: 0,
        }));
        assert_eq!(state.input, "draft beta");
    }

    #[test]
    fn session_restore_clears_stale_edit_rewind() {
        let mut state = TuiState::new();
        prompt(&mut state, "first");
        prompt(&mut state, "second");
        state.apply(key(KeyCode::Up));
        assert!(state.edit_rewind.is_some());
        state.apply(Event::App(AppEvent::SessionRestored {
            id: "other".to_string(),
            messages: Vec::new(),
            tokens: 0,
            cost_micros: 0,
        }));
        assert!(state.edit_rewind.is_none());
        typed(&mut state, "fresh");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(!effects
            .iter()
            .any(|effect| matches!(effect, Effect::Rewind { .. })));
    }

    #[test]
    fn session_restore_clears_previous_todos() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::TodoUpdated(vec![TodoItem {
            text: "old plan".to_string(),
            done: false,
        }])));
        state.apply(Event::App(AppEvent::SessionRestored {
            id: "other".to_string(),
            messages: Vec::new(),
            tokens: 0,
            cost_micros: 0,
        }));
        assert!(state.todos.is_empty());
    }

    #[test]
    fn jump_to_turn_sets_transcript_target() {
        let mut state = TuiState::new();
        state.scroll_from_bottom = 12;
        state.apply(Event::App(AppEvent::JumpToTurn(3)));
        assert_eq!(state.jump_target, Some(3));
        assert_eq!(state.scroll_from_bottom, 0);
        assert_eq!(state.focus, Focus::Transcript);
    }

    #[test]
    fn refreshed_session_search_results_clamp_the_selection() {
        let mut state = TuiState::new();
        let entry = |id: &str| SessionSearchEntry {
            session_id: id.to_string(),
            title: None,
            snippet: String::new(),
            last_used: 0,
            message_index: 0,
        };
        state.session_picker = Some(SessionPicker {
            selected: 0,
            confirm_delete: false,
        });
        state.apply(key(KeyCode::Char('x')));
        state.apply(Event::App(AppEvent::SessionSearchResults(vec![
            entry("one"),
            entry("two"),
            entry("three"),
        ])));
        state.apply(key(KeyCode::Down));
        state.apply(key(KeyCode::Down));
        assert_eq!(state.session_picker.as_ref().unwrap().selected, 2);
        state.apply(Event::App(AppEvent::SessionSearchResults(vec![entry(
            "only",
        )])));
        assert_eq!(state.session_picker.as_ref().unwrap().selected, 0);
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::ResumeSessionAt {
                id: "only".to_string(),
                message_index: 0,
            }]
        );
    }

    #[test]
    fn session_picker_search_esc_clears_before_closing() {
        let mut state = TuiState::new();
        state.session_picker = Some(SessionPicker {
            selected: 0,
            confirm_delete: false,
        });
        state.apply(key(KeyCode::Char('x')));
        assert_eq!(state.session_search, "x");
        let effects = state.apply(key(KeyCode::Esc));
        assert!(effects.is_empty());
        assert!(state.session_search.is_empty());
        assert!(state.session_picker.is_some());
        state.apply(key(KeyCode::Esc));
        assert!(state.session_picker.is_none());
    }

    #[test]
    fn session_picker_exports_and_imports() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![SessionEntry {
            id: "abc".to_string(),
            title: None,
            model: "m".to_string(),
            messages: 2,
            updated_at: 10,
            tags: Vec::new(),
            pinned: false,
            folder: None,
        }])));
        state.session_picker = Some(SessionPicker {
            selected: 1,
            confirm_delete: false,
        });
        let effects = state.apply(key(KeyCode::Char('e')));
        assert_eq!(effects, vec![Effect::ExportSession("abc".to_string())]);

        state.apply(key(KeyCode::Char('i')));
        assert_eq!(state.session_import.as_deref(), Some(""));
        for ch in "/tmp/dump.json".chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::ImportSession("/tmp/dump.json".to_string())]
        );
        assert!(state.session_import.is_none());
    }
    #[test]
    fn budget_warning_adds_notice_and_marks_status_bar() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::BudgetWarning {
            scope: "session".to_string(),
            spent_micros: 820_000,
            cap_micros: 1_000_000,
        }));
        assert!(state.budget_warning);
        assert!(!state.budget_exceeded);
        let text = state.messages.last().expect("notice").text();
        assert!(text.contains("budget warning"));
        assert!(text.contains("82%"));
        assert!(text.contains("$0.8200"));
        assert!(text.contains("session_usd"));
        assert!(text.contains("config.toml"));
    }

    #[test]
    fn budget_exceeded_stops_turn_and_names_the_cap() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.status = Status::Streaming;
        state.apply(Event::App(AppEvent::BudgetExceeded {
            scope: "daily".to_string(),
            spent_micros: 2_000_000,
            cap_micros: 2_000_000,
        }));
        assert!(state.budget_warning);
        assert!(state.budget_exceeded);
        assert_eq!(state.status, Status::Idle);
        let text = state.messages.last().expect("notice").text();
        assert!(text.contains("budget exceeded"));
        assert!(text.contains("daily cap"));
        assert!(text.contains("$2.0000"));
        assert!(text.contains("turn stopped"));
        assert!(text.contains("daily_usd"));
        assert!(text.contains("config.toml"));
    }

    #[test]
    fn usage_ledger_event_populates_panel_data_and_usage_command_refreshes() {
        let mut state = TuiState::new();
        let view = crate::usage::UsageView {
            total: crate::usage::UsageTotalsView {
                cost_micros: 500_000,
                input_tokens: 10,
                output_tokens: 5,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
                requests: 1,
            },
            today: crate::usage::UsageTotalsView {
                cost_micros: 500_000,
                input_tokens: 10,
                output_tokens: 5,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
                requests: 1,
            },
            last_days: vec![crate::usage::UsageDayView {
                day: "2027-01-01".to_string(),
                totals: crate::usage::UsageTotalsView {
                    cost_micros: 500_000,
                    input_tokens: 10,
                    output_tokens: 5,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    requests: 1,
                },
            }],
            by_model: vec![(
                "demo".to_string(),
                crate::usage::UsageTotalsView {
                    cost_micros: 500_000,
                    input_tokens: 10,
                    output_tokens: 5,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    requests: 1,
                },
            )],
            by_provider: vec![(
                "demo".to_string(),
                crate::usage::UsageTotalsView {
                    cost_micros: 500_000,
                    input_tokens: 10,
                    output_tokens: 5,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    requests: 1,
                },
            )],
            session: None,
        };
        state.apply(Event::App(AppEvent::UsageLedger(view.clone())));
        assert_eq!(state.usage, Some(view));
        typed(&mut state, "/usage");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::RefreshUsage]);
        assert_eq!(state.tab, SideTab::Usage);
        assert!(state.sidebar_open);
    }

    #[test]
    fn number_key_four_selects_usage_tab_and_requests_refresh() {
        let mut state = TuiState::new();
        state.focus = Focus::Transcript;
        let effects = state.apply(key(KeyCode::Char('4')));
        assert_eq!(effects, vec![Effect::RefreshUsage]);
        assert_eq!(state.tab, SideTab::Usage);
    }

    #[test]
    fn ctrl_p_opens_command_palette_and_dispatches_keybinding_help() {
        let mut state = TuiState::new();
        state.apply(ctrl('p'));
        assert!(state.command_palette.is_some());
        typed(&mut state, "keybind");
        let matches = state.command_palette_matches();
        assert_eq!(matches[0].id, "help");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state.command_palette.is_none());
        assert!(state.help_open);
        assert_eq!(state.palette_recent[0], "help");
    }

    #[test]
    fn command_palette_recent_choices_come_first_when_query_empty() {
        let mut state = TuiState::new();
        state.apply(ctrl('p'));
        typed(&mut state, "panel diff");
        let matches = state.command_palette_matches();
        assert_eq!(matches[0].id, "tab.diff");
        state.apply(key(KeyCode::Enter));
        assert_eq!(state.tab, SideTab::Diff);
        assert!(state.sidebar_open);
        state.apply(ctrl('p'));
        let matches = state.command_palette_matches();
        assert_eq!(matches[0].id, "tab.diff");
        assert_eq!(matches[1].id, "session.new");
    }

    #[test]
    fn command_palette_dispatches_theme_agent_skill_and_model_actions() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SkillsLoaded(vec![(
            "reviewer".to_string(),
            "Review a diff".to_string(),
        )])));
        state.apply(Event::App(AppEvent::AgentsLoaded(vec![(
            "general".to_string(),
            "Full read/write agent".to_string(),
        )])));
        state.apply(ctrl('p'));
        typed(&mut state, "forest");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::SaveTheme {
                theme: "forest".to_string()
            }]
        );
        assert_eq!(state.theme_name, "forest");

        state.apply(ctrl('p'));
        typed(&mut state, "agent general");
        let matches = state.command_palette_matches();
        assert_eq!(matches[0].id, "agent:general");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::SetAgent("general".to_string())]);

        state.apply(ctrl('p'));
        typed(&mut state, "reviewer");
        let matches = state.command_palette_matches();
        assert_eq!(matches[0].id, "skill:reviewer");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::RunSkill("reviewer".to_string())]);

        state.apply(ctrl('p'));
        typed(&mut state, "switch model");
        let matches = state.command_palette_matches();
        assert_eq!(matches[0].id, "model.pick");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state.model_picker.is_some());
    }

    #[test]
    fn leader_chord_and_escape_control_the_command_palette() {
        let mut state = TuiState::new();
        state.apply(ctrl('x'));
        assert!(state.leader_pending);
        state.apply(key(KeyCode::Char('p')));
        assert!(!state.leader_pending);
        assert!(state.command_palette.is_some());
        state.apply(key(KeyCode::Esc));
        assert!(state.command_palette.is_none());
        state.apply(ctrl('x'));
        state.apply(key(KeyCode::Char('z')));
        assert!(state.command_palette.is_none());
        assert_eq!(state.input, "");
    }

    #[test]
    fn command_palette_moves_selection_and_runs_session_new() {
        let mut state = TuiState::new();
        state.apply(ctrl('p'));
        let before = state.command_palette_index();
        state.apply(key(KeyCode::Down));
        assert_eq!(state.command_palette_index(), before + 1);
        state.apply(key(KeyCode::Up));
        assert_eq!(state.command_palette_index(), before);
        typed(&mut state, "new");
        let matches = state.command_palette_matches();
        assert_eq!(matches[0].id, "session.new");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::NewSession]);
    }

    #[test]
    fn cwd_command_opens_workspace_picker_and_selecting_returns_change_effect() {
        let root = std::env::temp_dir().join(format!("tipple-state-cwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let mut state = TuiState::new();
        state.cwd = root.display().to_string();
        typed(&mut state, "/cwd");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        let picker = state.workspace_picker.as_ref().expect("picker");
        assert_eq!(picker.current, root.display().to_string());
        assert!(picker.entries.iter().any(|entry| entry.name == "sub"));
        typed(&mut state, "sub");
        let effects = state.apply(key(KeyCode::Enter));
        let expected = root
            .join("sub")
            .canonicalize()
            .unwrap()
            .display()
            .to_string();
        assert_eq!(effects, vec![Effect::ChangeWorkspace(expected.clone())]);
        assert!(state.workspace_picker.is_none());
        assert_eq!(state.cwd, expected);
        assert_eq!(state.workspace_recents[0], expected);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cwd_command_with_path_and_missing_path() {
        let root =
            std::env::temp_dir().join(format!("tipple-state-cwd-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("project")).unwrap();
        let mut state = TuiState::new();
        let target = root.join("project");
        typed(&mut state, &format!("/cwd {}", target.display()));
        let effects = state.apply(key(KeyCode::Enter));
        let expected = target.canonicalize().unwrap().display().to_string();
        assert_eq!(effects, vec![Effect::ChangeWorkspace(expected.clone())]);
        assert_eq!(state.cwd, expected);
        typed(&mut state, "/cwd /definitely/missing/path");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state
            .info
            .as_deref()
            .unwrap_or("")
            .contains("not a directory"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_picker_browses_and_closes() {
        let root = std::env::temp_dir().join(format!("tipple-state-browse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("child")).unwrap();
        let mut state = TuiState::new();
        state.cwd = root.display().to_string();
        typed(&mut state, "/cwd");
        state.apply(key(KeyCode::Enter));
        typed(&mut state, "child");
        state.apply(key(KeyCode::Tab));
        let picker = state.workspace_picker.as_ref().expect("picker");
        assert_eq!(
            picker.current,
            root.join("child")
                .canonicalize()
                .unwrap()
                .display()
                .to_string()
        );
        assert_eq!(picker.query, "");
        state.apply(key(KeyCode::Left));
        let picker = state.workspace_picker.as_ref().expect("picker");
        assert_eq!(
            picker.current,
            root.canonicalize().unwrap().display().to_string()
        );
        state.apply(key(KeyCode::Esc));
        assert!(state.workspace_picker.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn diagnostics_tool_completion_sets_summary_and_status_marker() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "diagnostics".to_string(),
            summary: "{\"files\":[\"src/lib.rs\"]}".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallProgress(
            "$ cargo check (failed)\nsrc/lib.rs:1: error[E0425]: missing\nsrc/lib.rs:4: warning: unused\n".to_string(),
        )));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: false }));
        let summary = state.last_diagnostics.expect("diagnostics summary");
        assert_eq!(summary.errors, 1);
        assert_eq!(summary.warnings, 1);
        let call = &state.messages.last().unwrap().tools()[0];
        assert_eq!(call.name, "diagnostics");
        state.last_diagnostics = Some(crate::diagnostics::summarize("ok"));
        assert!(state.last_diagnostics.unwrap().clean());
    }

    #[test]
    fn second_opinion_overlay_supports_resolved_and_logged_override() {
        let mut state = TuiState::new();
        let report = tipple_loop::SecondOpinionReport {
            provider: "mock".to_string(),
            model: "reviewer-1".to_string(),
            summary: "Found an issue".to_string(),
            findings: vec![tipple_loop::SecondOpinionFinding {
                severity: "high".to_string(),
                file: Some("src/lib.rs".to_string()),
                line: Some(7),
                reason: "drops the last item".to_string(),
            }],
            blocking: true,
            warnings: Vec::new(),
        };
        state.apply(Event::App(AppEvent::SecondOpinionRequested {
            request_id: 4,
            report: report.clone(),
        }));
        assert!(state.second_opinion.is_some());
        let effects = state.apply(key(KeyCode::Char('a')));
        assert_eq!(
            effects,
            vec![Effect::ResolveSecondOpinion {
                request_id: 4,
                override_reason: None,
            }]
        );
        assert!(state.second_opinion.is_none());

        state.apply(Event::App(AppEvent::SecondOpinionRequested {
            request_id: 5,
            report,
        }));
        state.apply(key(KeyCode::Char('o')));
        for ch in "checked manually".chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::ResolveSecondOpinion {
                request_id: 5,
                override_reason: Some("checked manually".to_string()),
            }]
        );
    }

    #[test]
    fn memory_overlay_lists_adds_and_removes_project_entries() {
        let root = std::env::temp_dir().join(format!("tipple-state-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".tippletree")).unwrap();
        std::fs::write(root.join(".tippletree/memory.md"), "- Prefer small diffs\n").unwrap();
        let mut state = TuiState::new();
        state.cwd = root.display().to_string();
        typed(&mut state, "/memory");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        let overlay = state.memory_overlay.as_ref().expect("memory overlay");
        assert_eq!(overlay.selected, 0);
        assert!(overlay.adding.is_none());
        assert_eq!(state.memory_entries.len(), 1);
        assert_eq!(state.memory_entries[0].text, "Prefer small diffs");

        state.apply(key(KeyCode::Char('d')));
        assert!(state.memory_overlay.as_ref().unwrap().message.is_some());
        assert!(state
            .memory_entries
            .iter()
            .all(|entry| entry.text != "Prefer small diffs"));

        state.apply(key(KeyCode::Char('a')));
        assert_eq!(
            state.memory_overlay.as_ref().unwrap().adding.as_deref(),
            Some("")
        );
        for ch in "Use tabs".chars() {
            state.apply(key(KeyCode::Char(ch)));
        }
        state.apply(key(KeyCode::Enter));
        let overlay = state.memory_overlay.as_ref().expect("overlay");
        assert!(overlay.adding.is_none());
        assert!(overlay
            .message
            .as_deref()
            .unwrap_or("")
            .contains("added to project memory"));
        assert!(state
            .memory_entries
            .iter()
            .any(|entry| entry.text == "Use tabs"
                && entry.scope == tipple_config::MemoryScope::Project));
        state.apply(key(KeyCode::Esc));
        assert!(state.memory_overlay.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn memory_overlay_scope_toggle_and_selection_navigation() {
        let root =
            std::env::temp_dir().join(format!("tipple-state-memory-nav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut state = TuiState::new();
        state.cwd = root.display().to_string();
        state.memory_entries = vec![
            tipple_config::MemoryEntry {
                scope: tipple_config::MemoryScope::Global,
                text: "first".to_string(),
            },
            tipple_config::MemoryEntry {
                scope: tipple_config::MemoryScope::Project,
                text: "second".to_string(),
            },
        ];
        state.memory_overlay = Some(MemoryOverlay {
            selected: 0,
            adding: None,
            add_scope: tipple_config::MemoryScope::Project,
            message: None,
        });
        state.apply(key(KeyCode::Down));
        assert_eq!(state.memory_overlay.as_ref().unwrap().selected, 1);
        state.apply(key(KeyCode::Down));
        assert_eq!(state.memory_overlay.as_ref().unwrap().selected, 1);
        state.apply(key(KeyCode::Up));
        assert_eq!(state.memory_overlay.as_ref().unwrap().selected, 0);
        state.apply(key(KeyCode::Char('a')));
        state.apply(key(KeyCode::Tab));
        assert_eq!(
            state.memory_overlay.as_ref().unwrap().add_scope,
            tipple_config::MemoryScope::Global
        );
        state.apply(key(KeyCode::Tab));
        assert_eq!(
            state.memory_overlay.as_ref().unwrap().add_scope,
            tipple_config::MemoryScope::Project
        );
        state.apply(key(KeyCode::Esc));
        assert!(state.memory_overlay.as_ref().unwrap().adding.is_none());
        state.apply(key(KeyCode::Esc));
        assert!(state.memory_overlay.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_memory_row_opens_the_memory_overlay() {
        let mut state = TuiState::new();
        state.memory_entries = vec![tipple_config::MemoryEntry {
            scope: tipple_config::MemoryScope::Global,
            text: "remember this".to_string(),
        }];
        state.settings_open = true;
        state.settings_selected = 9;
        state.apply(key(KeyCode::Enter));
        assert!(!state.settings_open);
        assert!(state.memory_overlay.is_some());
    }

    #[test]
    fn safeguard_banner_and_error_card_stay_with_their_tab() {
        let mut state = TuiState::new();
        state.safeguard_banner = Some("blocked: outside workspace".to_string());
        state.error_card = Some(crate::errors::classify_error(
            "401 unauthorized",
            Some("anthropic"),
        ));
        state.open_new_tab();
        assert!(state.safeguard_banner.is_none());
        assert!(state.error_card.is_none());
        state.switch_tab(0);
        assert_eq!(
            state.safeguard_banner.as_deref(),
            Some("blocked: outside workspace")
        );
        assert!(state.error_card.is_some());
    }

    #[test]
    fn diff_review_overlay_marks_hunks_and_closes_on_enter() {
        let mut state = TuiState::new();
        state.diff_review = crate::diff_review::DiffReview::new(vec![
            crate::diff_review::ReviewHunk {
                path: "src/lib.rs".to_string(),
                index: 0,
                header: "@@ -1,1 +1,1 @@".to_string(),
                lines: vec!["-a".to_string(), "+b".to_string()],
            },
            crate::diff_review::ReviewHunk {
                path: "src/lib.rs".to_string(),
                index: 1,
                header: "@@ -5,1 +5,1 @@".to_string(),
                lines: vec!["-c".to_string(), "+d".to_string()],
            },
        ]);
        state.apply(key(KeyCode::Char('r')));
        state.apply(key(KeyCode::Char('j')));
        state.apply(key(KeyCode::Char('a')));
        let review = state.diff_review.as_ref().expect("review stays open");
        assert_eq!(
            review.verdicts,
            vec![
                crate::diff_review::HunkVerdict::Revert,
                crate::diff_review::HunkVerdict::Accept
            ]
        );
        state.apply(key(KeyCode::Char('A')));
        let review = state.diff_review.as_ref().expect("review stays open");
        assert!(review
            .verdicts
            .iter()
            .all(|verdict| *verdict == crate::diff_review::HunkVerdict::Accept));
        state.apply(key(KeyCode::Enter));
        assert!(state.diff_review.is_none());
        assert_eq!(state.info.as_deref(), Some("kept every hunk"));
    }

    #[test]
    fn review_overlay_approves_rejects_and_edits_hunks() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::ReviewRequested {
            request_id: 9,
            change: tipple_tools::PendingChange {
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
            },
        }));
        assert!(state.review.is_some());
        state.apply(key(KeyCode::Char('a')));
        let effects = state.apply(key(KeyCode::Char('r')));
        assert!(effects.is_empty());
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            Effect::ResolveReview {
                request_id,
                response,
            } => {
                assert_eq!(*request_id, 9);
                assert!(response.accepted);
                assert_eq!(
                    response.choices,
                    vec![
                        tipple_tools::HunkChoice::Approve,
                        tipple_tools::HunkChoice::Reject
                    ]
                );
            }
            other => panic!("unexpected effect: {other:?}"),
        }
        assert!(state.review.is_none());

        state.apply(Event::App(AppEvent::ReviewRequested {
            request_id: 10,
            change: tipple_tools::PendingChange {
                tool: "write".to_string(),
                path: "a.txt".to_string(),
                full_path: "/tmp/a.txt".to_string(),
                old_content: "a\n".to_string(),
                new_content: "b\n".to_string(),
                hunks: vec![tipple_tools::PendingHunk {
                    old_start: 0,
                    new_start: 0,
                    old_lines: vec!["a".to_string()],
                    new_lines: vec!["b".to_string()],
                }],
            },
        }));
        state.apply(key(KeyCode::Char('e')));
        state.apply(key(KeyCode::Char('x')));
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        let effects = state.apply(key(KeyCode::Enter));
        match &effects[0] {
            Effect::ResolveReview { response, .. } => {
                assert_eq!(
                    response.choices,
                    vec![tipple_tools::HunkChoice::Edit("bx".to_string())]
                );
            }
            other => panic!("unexpected effect: {other:?}"),
        }
    }

    #[test]
    fn concurrent_approval_requests_queue_without_overwriting() {
        let mut state = TuiState::new();
        for id in [1, 2] {
            state.apply(Event::App(AppEvent::PermissionRequested {
                request_id: id,
                tool: "shell".to_string(),
                input: r#"{"command":"cargo test"}"#.to_string(),
            }));
        }
        assert_eq!(
            state.approval.as_ref().map(|prompt| prompt.request_id),
            Some(1)
        );
        assert_eq!(state.approval_queue.len(), 1);
        let effects = state.apply(key(KeyCode::Char('y')));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Approve {
                request_id: 1,
                decision: ApprovalDecision::AllowOnce
            }]
        ));
        assert_eq!(
            state.approval.as_ref().map(|prompt| prompt.request_id),
            Some(2)
        );
        assert!(state.approval_queue.is_empty());
        let effects = state.apply(key(KeyCode::Char('d')));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Approve {
                request_id: 2,
                decision: ApprovalDecision::Deny
            }]
        ));
        assert!(state.approval.is_none());
    }

    #[test]
    fn ctrl_c_cancels_turn_and_clears_queued_approvals() {
        let mut state = TuiState::new();
        for id in [1, 2] {
            state.apply(Event::App(AppEvent::PermissionRequested {
                request_id: id,
                tool: "shell".to_string(),
                input: r#"{"command":"cargo test"}"#.to_string(),
            }));
        }
        assert!(state.approval.is_some());
        assert_eq!(state.approval_queue.len(), 1);
        let effects = state.apply(ctrl('c'));
        assert_eq!(effects, vec![Effect::Interrupt]);
        assert!(state.approval.is_none());
        assert!(state.approval_queue.is_empty());
        assert!(!state.is_streaming());
    }

    #[test]
    fn starting_a_user_turn_clears_previous_error_card() {
        let mut state = TuiState::new();
        state.error_card = Some(crate::errors::classify_error(
            "provider request failed: unauthorized",
            Some("anthropic"),
        ));
        state.apply(Event::App(AppEvent::MessageStarted(Role::User)));
        assert!(state.error_card.is_none());
    }

    #[test]
    fn starting_a_user_turn_clears_stale_toast() {
        let mut state = TuiState::new();
        state.info = Some("copied 12 chars".to_string());
        state.apply(Event::App(AppEvent::MessageStarted(Role::User)));
        assert!(state.info.is_none());
    }

    #[test]
    fn approval_keys_never_default_to_allow() {
        let mut state = TuiState::new();
        let request = |state: &mut TuiState, id: u64| {
            state.apply(Event::App(AppEvent::PermissionRequested {
                request_id: id,
                tool: "shell".to_string(),
                input: r#"{"command":"cargo test"}"#.to_string(),
            }));
        };
        request(&mut state, 1);
        assert!(state.approval.is_some());
        assert!(state.apply(key(KeyCode::Char('x'))).is_empty());
        assert!(state.approval.is_some());
        assert_eq!(
            state.apply(key(KeyCode::Char('d'))),
            vec![Effect::Approve {
                request_id: 1,
                decision: ApprovalDecision::Deny
            }]
        );
        request(&mut state, 2);
        assert_eq!(
            state.apply(key(KeyCode::Enter)),
            vec![Effect::Approve {
                request_id: 2,
                decision: ApprovalDecision::Deny
            }]
        );
        request(&mut state, 3);
        assert_eq!(
            state.apply(key(KeyCode::Esc)),
            vec![Effect::Approve {
                request_id: 3,
                decision: ApprovalDecision::Deny
            }]
        );
        request(&mut state, 4);
        assert_eq!(
            state.apply(key(KeyCode::Char('a'))),
            vec![Effect::Approve {
                request_id: 4,
                decision: ApprovalDecision::AlwaysAllow
            }]
        );
        request(&mut state, 5);
        assert_eq!(
            state.apply(key(KeyCode::Char('y'))),
            vec![Effect::Approve {
                request_id: 5,
                decision: ApprovalDecision::AllowOnce
            }]
        );
    }

    #[test]
    fn permissions_overlay_lists_toggles_and_removes_grants() {
        let mut state = TuiState::new();
        let config_entry = PermissionEntry {
            tool: "shell".to_string(),
            pattern: "cargo *".to_string(),
            decision: "allow".to_string(),
            source: "config".to_string(),
        };
        let session_entry = PermissionEntry {
            tool: "write".to_string(),
            pattern: "src/lib.rs".to_string(),
            decision: "allow".to_string(),
            source: "session".to_string(),
        };
        state.apply(Event::App(AppEvent::PermissionsLoaded(vec![
            config_entry.clone(),
            session_entry.clone(),
        ])));
        typed(&mut state, "/permissions");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::RefreshPermissions]);
        assert!(state.permissions_overlay.is_some());
        assert_eq!(state.permissions.len(), 2);
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::TogglePermission(config_entry.clone())]
        );
        let effects = state.apply(key(KeyCode::Char('d')));
        assert!(effects.is_empty());
        assert_eq!(
            state
                .permissions_overlay
                .as_ref()
                .and_then(|overlay| overlay.message.as_deref()),
            Some("only session grants can be removed")
        );
        state.apply(key(KeyCode::Down));
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::TogglePermission(session_entry.clone())]
        );
        let effects = state.apply(key(KeyCode::Char('d')));
        assert_eq!(effects, vec![Effect::RemoveSessionGrant(session_entry)]);
        let effects = state.apply(key(KeyCode::Char('r')));
        assert_eq!(effects, vec![Effect::RefreshPermissions]);
        state.apply(key(KeyCode::Esc));
        assert!(state.permissions_overlay.is_none());
    }

    #[test]
    fn palette_lists_custom_themes_with_builtins() {
        let user = std::env::temp_dir().join(format!("tipple-palette-user-{}", std::process::id()));
        let project =
            std::env::temp_dir().join(format!("tipple-palette-project-{}", std::process::id()));
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(user.join("aurora.toml"), "accent = \"#112233\"\n").unwrap();
        let catalog = crate::theme::ThemeCatalog::load_with_dirs(&user, &project);
        let items = palette_theme_items(&catalog.names(), "aurora");
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert!(ids.contains(&"theme:dark"));
        assert!(ids.contains(&"theme:aurora"));
        assert_eq!(items.len(), catalog.len());
        let aurora = items.iter().find(|item| item.id == "theme:aurora").unwrap();
        assert_eq!(aurora.title, "Theme: aurora (active)");
        let dark = items.iter().find(|item| item.id == "theme:dark").unwrap();
        assert_eq!(dark.title, "Theme: dark");
        let _ = std::fs::remove_dir_all(&user);
        let _ = std::fs::remove_dir_all(&project);
    }

    fn prompt(state: &mut TuiState, text: &str) {
        typed(state, text);
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects
            .iter()
            .any(|effect| matches!(effect, Effect::Submit(_))));
        state.apply(Event::App(AppEvent::MessageCompleted));
    }

    #[test]
    fn up_on_empty_composer_edits_and_resends_last_user_message() {
        let mut state = TuiState::new();
        prompt(&mut state, "first");
        prompt(&mut state, "second");
        let second_index = state.messages.len() - 1;
        assert_eq!(state.messages[second_index].text(), "second");
        state.apply(key(KeyCode::Up));
        assert_eq!(state.input, "second");
        assert_eq!(state.edit_rewind, Some(second_index));
        typed(&mut state, " edited");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Rewind {
                keep_user_messages: 1,
                revert_checkpoint: None
            }
        )));
        assert!(effects
            .iter()
            .any(|effect| matches!(effect, Effect::Submit(text) if text == "second edited")));
        assert_eq!(state.messages.len(), 2);
        assert_eq!(state.messages[0].text(), "first");
        assert_eq!(state.messages[1].text(), "second edited");
        assert!(state.edit_rewind.is_none());
    }

    #[test]
    fn slash_edit_loads_last_user_message_without_truncating() {
        let mut state = TuiState::new();
        prompt(&mut state, "first");
        prompt(&mut state, "second");
        let before = state.messages.len();
        typed(&mut state, "/edit");
        state.apply(key(KeyCode::Enter));
        assert_eq!(state.input, "second");
        assert!(state.edit_rewind.is_some());
        assert_eq!(state.messages.len(), before);
    }

    #[test]
    fn rewind_command_opens_picker_and_selection_truncates_before_target() {
        let mut state = TuiState::new();
        prompt(&mut state, "first");
        prompt(&mut state, "second");
        typed(&mut state, "/rewind");
        state.apply(key(KeyCode::Enter));
        let picker = state.rewind_picker.as_ref().expect("picker open");
        assert_eq!(picker.targets.len(), 2);
        assert_eq!(picker.targets[0].preview, "second");
        assert_eq!(picker.targets[1].preview, "first");
        state.apply(key(KeyCode::Down));
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Rewind {
                keep_user_messages: 0,
                revert_checkpoint: None
            }
        )));
        assert!(state.rewind_picker.is_none());
        assert!(state.messages.is_empty());
        assert_eq!(state.input, "first");
    }

    #[test]
    fn rewind_with_count_jumps_back_and_offers_checkpoint_revert() {
        let mut state = TuiState::new();
        prompt(&mut state, "first");
        prompt(&mut state, "second");
        prompt(&mut state, "third");
        typed(&mut state, "/rewind 2");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Rewind {
                keep_user_messages: 1,
                revert_checkpoint: None
            }
        )));
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].text(), "first");
        assert_eq!(state.input, "second");

        let mut confirm_state = TuiState::new();
        prompt(&mut confirm_state, "one");
        prompt(&mut confirm_state, "two");
        confirm_state.rewind_confirm = Some(RewindConfirm {
            keep: 1,
            keep_user_messages: 1,
            text: "two".to_string(),
            checkpoints: 2,
            revert_checkpoint: 7,
        });
        let effects = confirm_state.apply(key(KeyCode::Char('y')));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Rewind {
                keep_user_messages: 1,
                revert_checkpoint: Some(7)
            }
        )));
        assert_eq!(confirm_state.messages.len(), 1);
        assert_eq!(confirm_state.input, "two");
    }

    #[test]
    fn rewind_is_rejected_while_streaming_and_for_bad_counts() {
        let mut state = TuiState::new();
        prompt(&mut state, "first");
        typed(&mut state, "second");
        state.apply(key(KeyCode::Enter));
        assert!(state.is_streaming());
        typed(&mut state, "/rewind 1");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state.messages.iter().any(
            |message| message.role == Role::System && message.text().contains("cannot rewind")
        ));
        state.apply(Event::App(AppEvent::MessageCompleted));
        typed(&mut state, "/rewind 5");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state
            .messages
            .iter()
            .any(|message| message.role == Role::System
                && message.text().contains("not enough user turns")));
    }

    fn temp_workspace(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-state-open-{label}-{}-{}",
            std::process::id(),
            now_millis()
        ));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "pub fn demo() {}\n").unwrap();
        std::fs::write(dir.join("README.md"), "# demo\n").unwrap();
        dir
    }

    #[test]
    fn transcript_file_references_open_with_enter_and_o() {
        let workspace = temp_workspace("links");
        let mut state = TuiState::new();
        state.cwd = workspace.display().to_string();
        state.messages.push(Message::new(
            Role::Assistant,
            "See `src/lib.rs:5` and README.md for details.",
        ));
        state.refresh_file_links();
        assert_eq!(state.file_links.len(), 2);
        assert_eq!(state.file_links[0].path, "src/lib.rs");
        state.focus = Focus::Transcript;
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::OpenFile {
                path: "src/lib.rs".to_string(),
                line: Some(5)
            }]
        );
        state.apply(key(KeyCode::Char(']')));
        let effects = state.apply(key(KeyCode::Char('o')));
        assert_eq!(
            effects,
            vec![Effect::OpenFile {
                path: "README.md".to_string(),
                line: None
            }]
        );
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn open_command_parses_line_numbers_and_reports_missing_files() {
        let workspace = temp_workspace("command");
        let mut state = TuiState::new();
        state.cwd = workspace.display().to_string();
        typed(&mut state, "/open src/lib.rs:12");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::OpenFile {
                path: "src/lib.rs".to_string(),
                line: Some(12)
            }]
        );
        typed(&mut state, "/open nope.rs");
        let effects = state.apply(key(KeyCode::Enter));
        assert!(effects.is_empty());
        assert!(state
            .messages
            .iter()
            .any(|message| message.role == Role::System
                && message.text().contains("file not found in workspace")));
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn touched_files_stay_with_their_tab_across_switches() {
        let workspace = temp_workspace("touched-tabs");
        let mut state = TuiState::new();
        state.cwd = workspace.display().to_string();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Tool)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "write".to_string(),
            summary: r#"{"path":"src/lib.rs","content":"x"}"#.to_string(),
        }));
        state.refresh_file_links();
        assert_eq!(state.touched_files, vec!["src/lib.rs".to_string()]);
        state.open_new_tab();
        assert!(state.touched_files.is_empty());
        state.switch_tab(0);
        assert_eq!(state.touched_files, vec!["src/lib.rs".to_string()]);
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn touched_files_list_opens_from_files_panel() {
        let workspace = temp_workspace("touched");
        let mut state = TuiState::new();
        state.cwd = workspace.display().to_string();
        state.sidebar_open = true;
        state.tab = SideTab::Files;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Tool)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "write".to_string(),
            summary: r#"{"path":"src/lib.rs","content":"x"}"#.to_string(),
        }));
        state.refresh_file_links();
        assert_eq!(state.touched_files, vec!["src/lib.rs".to_string()]);
        state.focus = Focus::Transcript;
        let effects = state.apply(key(KeyCode::Char('o')));
        assert_eq!(
            effects,
            vec![Effect::OpenFile {
                path: "src/lib.rs".to_string(),
                line: None
            }]
        );
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn search_overlay_query_filters_and_debounce() {
        let mut state = TuiState::new();
        state.cwd = "/repo".to_string();
        typed(&mut state, "/search needle");
        state.apply(key(KeyCode::Enter));
        let search = state
            .workspace_search
            .as_ref()
            .expect("search overlay open");
        assert_eq!(search.query, "needle");
        assert_eq!(search.focus, SearchFocus::Query);
        assert!(state.take_search_request().is_none());
        state.apply(Event::Tick(130));
        let request = state.take_search_request().expect("debounced request");
        assert_eq!(request.query, "needle");
        assert_eq!(request.cwd, "/repo");
        assert_eq!(request.limit, crate::search::MAX_SEARCH_RESULTS);
        assert!(!request.case_sensitive);
        assert_eq!(request.include_glob, "");
        state.apply(key(KeyCode::Tab));
        typed(&mut state, "*.rs");
        state.apply(key(KeyCode::Tab));
        state.apply(key(KeyCode::Char(' ')));
        {
            let search = state.workspace_search.as_ref().unwrap();
            assert_eq!(search.focus, SearchFocus::Case);
            assert_eq!(search.include_glob, "*.rs");
            assert!(search.case_sensitive);
        }
        assert!(state.take_search_request().is_none());
        state.apply(Event::Tick(130));
        let request = state.take_search_request().expect("filtered request");
        assert_eq!(request.include_glob, "*.rs");
        assert!(request.case_sensitive);
        assert_eq!(request.seq, 2);
    }

    #[test]
    fn search_results_group_select_open_and_mark_more() {
        let mut state = TuiState::new();
        let modifiers = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
        state.apply(Event::Key(KeyEvent::new(KeyCode::Char('F'), modifiers)));
        assert!(state.workspace_search.is_some());
        state.workspace_search.as_mut().unwrap().query = "needle".to_string();
        state
            .workspace_search
            .as_mut()
            .unwrap()
            .mark_dirty(state.elapsed_ms);
        state.apply(Event::Tick(130));
        let request = state.take_search_request().unwrap();
        let output = crate::search::SearchOutput {
            matches: vec![
                crate::search::SearchMatch {
                    path: "src/a.rs".to_string(),
                    line: 3,
                    text: "let needle = 1;".to_string(),
                },
                crate::search::SearchMatch {
                    path: "src/a.rs".to_string(),
                    line: 9,
                    text: "needle again".to_string(),
                },
                crate::search::SearchMatch {
                    path: "README.md".to_string(),
                    line: 1,
                    text: "needle docs".to_string(),
                },
            ],
            truncated: true,
            error: None,
        };
        state.apply(Event::App(AppEvent::SearchResults {
            seq: request.seq,
            output,
        }));
        let search = state.workspace_search.as_ref().unwrap();
        assert_eq!(search.matches.len(), 3);
        assert_eq!(search.groups.len(), 2);
        assert_eq!(search.groups[0].path, "src/a.rs");
        assert_eq!(search.groups[0].matches.len(), 2);
        assert!(search.truncated);
        state.apply(key(KeyCode::Down));
        assert_eq!(state.workspace_search.as_ref().unwrap().selected, 1);
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(
            effects,
            vec![Effect::OpenFile {
                path: "src/a.rs".to_string(),
                line: Some(9)
            }]
        );
        assert!(state.workspace_search.is_none());
    }

    #[test]
    fn stale_search_results_are_ignored() {
        let mut state = TuiState::new();
        state.workspace_search = Some(WorkspaceSearch::new("needle".to_string(), 0));
        state.elapsed_ms = 200;
        let request = state.take_search_request().unwrap();
        let mut search = state.workspace_search.take().unwrap();
        search.apply_output(
            request.seq + 1,
            SearchOutput {
                matches: vec![crate::search::SearchMatch {
                    path: "new.rs".to_string(),
                    line: 1,
                    text: "new".to_string(),
                }],
                truncated: false,
                error: None,
            },
        );
        search.apply_output(
            request.seq,
            SearchOutput {
                matches: vec![crate::search::SearchMatch {
                    path: "old.rs".to_string(),
                    line: 1,
                    text: "old".to_string(),
                }],
                truncated: false,
                error: None,
            },
        );
        assert_eq!(search.matches.len(), 1);
        assert_eq!(search.matches[0].path, "new.rs");
    }

    fn ctrl_key(ch: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL))
    }

    fn alt_digit(ch: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::ALT))
    }

    #[test]
    fn tabs_preserve_transcripts_drafts_and_scroll() {
        let mut state = TuiState::new();
        state.session_id = "abc".to_string();
        state.messages.push(Message::new(Role::User, "one"));
        state.input = "draft one".to_string();
        state.cursor = 8;
        state.scroll_from_bottom = 5;
        state.apply(ctrl_key('t'));
        assert_eq!(state.session_tabs.len(), 2);
        assert_eq!(state.active_tab, 1);
        assert!(state.messages.is_empty());
        assert_eq!(state.input, "");
        state.input = "draft two".to_string();
        state.cursor = 9;
        state.scroll_from_bottom = 2;
        let effects = state.apply(alt_digit('1'));
        assert!(effects.is_empty());
        assert_eq!(state.active_tab, 0);
        assert_eq!(state.input, "draft one");
        assert_eq!(state.cursor, 8);
        assert_eq!(state.scroll_from_bottom, 5);
        assert_eq!(state.messages[0].text(), "one");
        let effects = state.apply(alt_digit('2'));
        assert!(effects.is_empty());
        assert_eq!(state.active_tab, 1);
        assert_eq!(state.input, "draft two");
        assert_eq!(state.cursor, 9);
        assert_eq!(state.scroll_from_bottom, 2);
        let labels = state.tab_labels();
        assert_eq!(labels.len(), 2);
        assert!(labels[1].1);
    }

    #[test]
    fn close_tab_flows_and_streaming_confirmation() {
        let mut state = TuiState::new();
        state.session_id = "abc".to_string();
        state.input = "keep me".to_string();
        state.apply(ctrl_key('t'));
        assert_eq!(state.session_tabs.len(), 2);
        let effects = state.apply(ctrl_key('w'));
        assert!(effects.is_empty());
        assert_eq!(state.session_tabs.len(), 1);
        assert_eq!(state.input, "keep me");

        state.session_id = "stream".to_string();
        state.apply(ctrl_key('t'));
        typed(&mut state, "hi");
        state.apply(key(KeyCode::Enter));
        assert!(state.is_streaming());
        let effects = state.apply(ctrl_key('w'));
        assert!(effects.is_empty());
        assert!(state.tab_close_confirm);
        assert_eq!(state.session_tabs.len(), 2);
        let effects = state.apply(key(KeyCode::Esc));
        assert!(effects.is_empty());
        assert!(!state.tab_close_confirm);
        assert_eq!(state.session_tabs.len(), 2);
        state.apply(ctrl_key('w'));
        let effects = state.apply(key(KeyCode::Char('y')));
        assert!(effects.is_empty());
        assert_eq!(state.session_tabs.len(), 1);
        assert!(!state.tab_close_confirm || state.status == Status::Idle);
    }

    #[test]
    fn background_tab_streaming_events_route_to_their_snapshot() {
        let mut state = TuiState::new();
        let tab_one = state.active_tab_id();
        state.session_id = "one".to_string();
        state
            .messages
            .push(Message::new(Role::User, "first tab prompt"));
        state.apply(ctrl_key('t'));
        let tab_two = state.active_tab_id();
        assert_ne!(tab_one, tab_two);
        assert_eq!(state.session_tabs.len(), 2);
        state.session_id = "two".to_string();
        state.apply_tab_event(tab_one, AppEvent::MessageStarted(Role::Assistant));
        state.apply_tab_event(tab_one, AppEvent::Delta("background answer".to_string()));
        state.apply_tab_event(tab_two, AppEvent::MessageStarted(Role::Assistant));
        state.apply_tab_event(tab_two, AppEvent::Delta("active answer".to_string()));
        assert_eq!(state.messages.last().unwrap().text(), "active answer");
        let snapshot = state
            .session_tabs
            .iter()
            .find(|tab| tab.id == tab_one)
            .unwrap();
        assert!(snapshot.streaming);
        assert!(snapshot
            .messages
            .iter()
            .any(|message| message.text() == "background answer"));
        let labels = state.tab_labels();
        assert!(labels
            .iter()
            .any(|(_, active, streaming)| !*active && *streaming));
        state.apply_tab_event(tab_one, AppEvent::MessageCompleted);
        state.apply_tab_event(tab_two, AppEvent::MessageCompleted);
        let snapshot = state
            .session_tabs
            .iter()
            .find(|tab| tab.id == tab_one)
            .unwrap();
        assert!(!snapshot.streaming);
        assert!(!state.is_streaming());
        let effects = state.apply(alt_digit('1'));
        assert!(effects.is_empty());
        assert_eq!(state.messages.last().unwrap().text(), "background answer");
    }

    #[test]
    fn closing_one_streaming_tab_keeps_the_other_tab_running() {
        let mut state = TuiState::new();
        let tab_one = state.active_tab_id();
        state.apply(ctrl_key('t'));
        state.apply_tab_event(tab_one, AppEvent::MessageStarted(Role::Assistant));
        state.apply_tab_event(tab_one, AppEvent::Delta("still going".to_string()));
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("active streaming".to_string())));
        assert!(state.is_streaming());
        let effects = state.apply(ctrl_key('w'));
        assert!(effects.is_empty());
        assert!(state.tab_close_confirm);
        let effects = state.apply(key(KeyCode::Char('y')));
        assert!(effects.is_empty());
        assert_eq!(state.session_tabs.len(), 1);
        assert_eq!(state.active_tab_id(), tab_one);
        let snapshot = state.session_tabs.first().unwrap();
        assert!(snapshot.streaming);
        assert!(snapshot
            .messages
            .iter()
            .any(|message| message.text() == "still going"));
        state.apply_tab_event(tab_one, AppEvent::MessageCompleted);
        assert!(!state.session_tabs[0].streaming);
    }

    #[test]
    fn remapped_keybindings_drive_the_reducer() {
        let mut state = TuiState::new();
        let mut overrides = std::collections::BTreeMap::new();
        overrides.insert("quit".to_string(), "ctrl+q".to_string());
        overrides.insert("command_palette".to_string(), "ctrl+shift+p".to_string());
        state.keymap = Keymap::from_config(&overrides);
        let old_quit = Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        let effects = state.apply(old_quit);
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::Quit)));
        assert!(!state.quit);
        let new_quit = Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        let effects = state.apply(new_quit);
        assert!(effects.iter().any(|effect| matches!(effect, Effect::Quit)));
        assert!(state.quit);
        let mut state = TuiState::new();
        state.keymap = Keymap::from_config(&overrides);
        let old_palette = Event::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        state.apply(old_palette);
        assert!(state.command_palette.is_none());
        let new_palette = Event::Key(KeyEvent::new(
            KeyCode::Char('P'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        state.apply(new_palette);
        assert!(state.command_palette.is_some());
    }

    #[test]
    fn conflicting_remaps_keep_first_binding_in_state() {
        let mut overrides = std::collections::BTreeMap::new();
        overrides.insert("new_tab".to_string(), "ctrl+p".to_string());
        let mut state = TuiState::new();
        state.keymap = Keymap::from_config(&overrides);
        let event = Event::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        state.apply(event);
        assert!(state.command_palette.is_some());
        assert_eq!(state.session_tabs.len(), 1);
    }

    #[test]
    fn export_command_writes_html_transcript() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-export-html-{}-{}",
            std::process::id(),
            now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = TuiState::new();
        state.cwd = dir.display().to_string();
        state
            .messages
            .push(Message::new(Role::User, "hello <world>"));
        typed(&mut state, "/export html");
        state.apply(key(KeyCode::Enter));
        let path = dir.join("tipple-transcript.html");
        let html = std::fs::read_to_string(&path).expect("html export written");
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("Tipple"));
        assert!(html.contains("hello &lt;world&gt;"));
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = TuiState::new();
        state.cwd = std::env::temp_dir().display().to_string();
        let custom = state.cwd.clone() + "/tipple-custom-export-test.html";
        typed(&mut state, "/export tipple-custom-export-test.html");
        state.apply(key(KeyCode::Enter));
        let html = std::fs::read_to_string(&custom).unwrap();
        assert!(html.contains("<!DOCTYPE html>"));
        let _ = std::fs::remove_file(&custom);
    }

    #[test]
    fn export_command_writes_pdf_transcript() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-export-pdf-{}-{}",
            std::process::id(),
            now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = TuiState::new();
        state.cwd = dir.display().to_string();
        state
            .messages
            .push(Message::new(Role::User, "hello pdf (report)"));
        state.messages.push(Message::new(Role::Assistant, "done"));
        typed(&mut state, "/export pdf");
        state.apply(key(KeyCode::Enter));
        let path = dir.join("tipple-transcript.pdf");
        let bytes = std::fs::read(&path).expect("pdf export written");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("hello pdf \\(report\\)"));
        assert!(text.contains("done"));
        assert!(text.contains("/BaseFont /Helvetica"));
        assert!(text.trim_end().ends_with("%%EOF"));
        assert!(state
            .messages
            .last()
            .unwrap()
            .text()
            .contains("exported transcript"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn turn_errors_set_friendly_error_card_and_auth_hint() {
        let mut state = TuiState::new();
        state.provider = "openai".to_string();
        state.apply(Event::App(AppEvent::TurnError(
            "provider configuration error: OPENAI_API_KEY is not set".to_string(),
        )));
        assert_eq!(state.status, Status::Idle);
        let card = state.error_card.clone().expect("error card");
        assert_eq!(card.class, crate::errors::ErrorClass::MissingKey);
        assert!(card.action.contains("tipple auth set openai"));
        assert_eq!(card.action_key, Some('a'));
        assert!(state
            .messages
            .iter()
            .any(|message| message.role == Role::System
                && message.text().contains("no API key configured for openai")));
        state.apply(key(KeyCode::Char('a')));
        assert!(state.error_card.is_none());
        assert!(state.messages.iter().any(|message| message
            .text()
            .contains("auth help: run `tipple auth set openai")));
        state.apply(Event::App(AppEvent::TurnError(
            "provider context overflow: maximum context length".to_string(),
        )));
        let card = state.error_card.clone().unwrap();
        assert_eq!(card.class, crate::errors::ErrorClass::ContextOverflow);
        assert!(card.action.contains("/compact"));
        state.apply(key(KeyCode::Esc));
        assert!(state.error_card.is_none());
    }

    #[test]
    fn surface_qa_tui_commands_execute_without_panicking() {
        let mut state = TuiState::new();
        let commands = [
            "/agent",
            "/animations",
            "/audit",
            "/checkpoints",
            "/ci",
            "/clear",
            "/commit",
            "/compact",
            "/copy",
            "/cwd",
            "/diff",
            "/edit",
            "/explain why",
            "/export",
            "/find",
            "/fork qa-fork",
            "/git status",
            "/help",
            "/images",
            "/issue",
            "/language",
            "/memory",
            "/model",
            "/mouse",
            "/new",
            "/open",
            "/permissions",
            "/pr",
            "/review",
            "/rewind",
            "/screen-reader",
            "/search qa",
            "/sessions",
            "/settings",
            "/skill",
            "/snippet explain what is this",
            "/theme",
            "/tool",
            "/undo",
            "/usage",
        ];
        for command in commands {
            let _ = state.execute_command(command);
        }
    }
}
