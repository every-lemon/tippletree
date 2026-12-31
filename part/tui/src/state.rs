use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub const SPINNER_FRAMES: [&str; 10] = [
    "⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏",
];

pub const SPINNER_FRAME_MS: u64 = 80;
pub const CURSOR_BLINK_MS: u64 = 500;
pub const SHIMMER_PERIOD_MS: u64 = 2000;
pub const ACTIVE_FRAME_MS: u64 = 33;
pub const IDLE_FRAME_MS: u64 = 250;

pub const COMMANDS: [(&str, &str); 6] = [
    ("/model", "Switch the active model"),
    ("/sessions", "New or resume a session"),
    ("/new", "Start a new session"),
    ("/clear", "Clear the transcript"),
    ("/help", "Show keys and commands"),
    ("/quit", "Exit TippleTree"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    Tool,
    System,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Reasoning(String),
    Tool(ToolCall),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
    pub streaming: bool,
}

impl Message {
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Self {
            role,
            parts: vec![Part::Text(text.into())],
            streaming: false,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalPrompt {
    pub request_id: u64,
    pub tool: String,
    pub input: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    pub id: String,
    pub model: String,
    pub messages: usize,
    pub updated_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredMessage {
    pub role: Role,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPicker {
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
    ToolCallStarted { name: String, summary: String },
    ToolCallProgress(String),
    ToolCallCompleted { ok: bool },
    MessageCompleted,
    Usage { tokens: u64, cost_micros: u64 },
    Info(String),
    PermissionRequested { request_id: u64, tool: String, input: String },
    SessionChanged { id: String },
    SessionsLoaded(Vec<SessionEntry>),
    SessionRestored { id: String, messages: Vec<RestoredMessage>, tokens: u64, cost_micros: u64 },
    RuntimeReady { provider: String, model: String, models: Vec<ModelOption> },
    TurnError(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Tick(u64),
    Key(KeyEvent),
    Paste(String),
    Resize(u16, u16),
    App(AppEvent),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Quit,
    Submit(String),
    Interrupt,
    Approve { request_id: u64, decision: ApprovalDecision },
    SwitchModel { provider: String, model: String },
    NewSession,
    ResumeSession(String),
    RefreshSessions,
}

pub struct TuiState {
    pub messages: Vec<Message>,
    pub input: String,
    pub cursor: usize,
    pub history: Vec<String>,
    pub history_pos: Option<usize>,
    pub focus: Focus,
    pub sidebar_open: bool,
    pub scroll_from_bottom: usize,
    pub status: Status,
    pub provider: String,
    pub model: String,
    pub models: Vec<ModelOption>,
    pub model_picker: Option<ModelPicker>,
    pub approval: Option<ApprovalPrompt>,
    pub session_id: String,
    pub session_picker: Option<SessionPicker>,
    pub sessions: Vec<SessionEntry>,
    pub ctrl_c_pending: bool,
    pub palette_selected: usize,
    pub help_open: bool,
    pub reasoning_expanded: bool,
    pub tools_expanded: bool,
    pub tokens: u64,
    pub cost_micros: u64,
    pub elapsed_ms: u64,
    pub quit: bool,
    pub had_user_message: bool,
    pub info: Option<String>,
}

impl Default for TuiState {
    fn default() -> Self {
        Self::new()
    }
}

impl TuiState {
    pub fn new() -> Self {
        Self {
            messages: Vec::new(),
            input: String::new(),
            cursor: 0,
            history: Vec::new(),
            history_pos: None,
            focus: Focus::Composer,
            sidebar_open: false,
            scroll_from_bottom: 0,
            status: Status::Idle,
            provider: "anthropic".to_string(),
            model: "claude-sonnet".to_string(),
            models: default_models(),
            model_picker: None,
            approval: None,
            session_id: String::new(),
            session_picker: None,
            sessions: Vec::new(),
            ctrl_c_pending: false,
            palette_selected: 0,
            help_open: false,
            reasoning_expanded: false,
            tools_expanded: false,
            tokens: 0,
            cost_micros: 0,
            elapsed_ms: 0,
            quit: false,
            had_user_message: false,
            info: None,
        }
    }

    pub fn is_streaming(&self) -> bool {
        self.status == Status::Streaming
    }

    pub fn is_splash(&self) -> bool {
        !self.had_user_message
    }

    pub fn is_animating(&self) -> bool {
        self.is_streaming() || self.is_splash()
    }

    pub fn frame_timeout_ms(&self) -> u64 {
        if self.is_animating() {
            ACTIVE_FRAME_MS
        } else {
            IDLE_FRAME_MS
        }
    }

    pub fn spinner_frame(&self) -> &'static str {
        let index = (self.elapsed_ms / SPINNER_FRAME_MS) as usize % SPINNER_FRAMES.len();
        SPINNER_FRAMES[index]
    }

    pub fn cursor_visible(&self) -> bool {
        (self.elapsed_ms / CURSOR_BLINK_MS) % 2 == 0 || self.is_streaming()
    }

    pub fn shimmer_phase(&self) -> f32 {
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

    pub fn palette_matches(&self) -> Vec<(&'static str, &'static str)> {
        let query = self.input.trim_start_matches('/').to_ascii_lowercase();
        let query = query.split_whitespace().next().unwrap_or("");
        COMMANDS
            .iter()
            .copied()
            .filter(|(name, _)| {
                let bare = name.trim_start_matches('/');
                bare.starts_with(&query)
            })
            .collect()
    }

    pub fn palette_index(&self) -> usize {
        let len = self.palette_matches().len();
        if len == 0 {
            0
        } else {
            self.palette_selected.min(len - 1)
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

    pub fn apply(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Tick(dt) => {
                self.elapsed_ms = self.elapsed_ms.saturating_add(dt);
                Vec::new()
            }
            Event::Key(key) => self.handle_key(key),
            Event::Paste(text) => {
                if self.focus == Focus::Composer && self.model_picker.is_none() {
                    self.insert_str(&text.replace(['\r', '\n'], " "));
                }
                Vec::new()
            }
            Event::Resize(_, _) => Vec::new(),
            Event::App(app) => {
                self.apply_app(app);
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
                });
                self.scroll_from_bottom = 0;
            }
            AppEvent::Delta(text) => {
                let message = self.current_message();
                match message.parts.last_mut() {
                    Some(Part::Text(existing)) => existing.push_str(&text),
                    _ => message.parts.push(Part::Text(text)),
                }
                self.status = Status::Streaming;
                self.scroll_from_bottom = 0;
            }
            AppEvent::ReasoningDelta(text) => {
                let message = self.current_message();
                match message.parts.last_mut() {
                    Some(Part::Reasoning(existing)) => existing.push_str(&text),
                    _ => message.parts.push(Part::Reasoning(text)),
                }
                self.status = Status::Streaming;
                self.scroll_from_bottom = 0;
            }
            AppEvent::ToolCallStarted { name, summary } => {
                let message = self.current_message();
                message.parts.push(Part::Tool(ToolCall {
                    name,
                    summary,
                    status: ToolStatus::Running,
                    output: String::new(),
                }));
                self.status = Status::Streaming;
                self.scroll_from_bottom = 0;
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
                        call.status = if ok {
                            ToolStatus::Done
                        } else {
                            ToolStatus::Failed
                        };
                        break;
                    }
                }
            }
            AppEvent::MessageCompleted => {
                if let Some(message) = self.messages.last_mut() {
                    message.streaming = false;
                }
                self.status = Status::Idle;
            }
            AppEvent::Usage { tokens, cost_micros } => {
                self.tokens = tokens;
                self.cost_micros = cost_micros;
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
                self.approval = Some(ApprovalPrompt {
                    request_id,
                    tool,
                    input,
                });
                self.status = Status::Streaming;
            }
            AppEvent::SessionChanged { id } => {
                self.session_id = id;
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
                self.session_id = id;
                self.messages.clear();
                self.had_user_message = !messages.is_empty();
                for entry in messages {
                    self.messages.push(Message::new(entry.role, entry.text));
                }
                self.tokens = tokens;
                self.cost_micros = cost_micros;
                self.status = Status::Idle;
                self.approval = None;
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
            AppEvent::TurnError(message) => {
                self.messages.push(Message::new(Role::System, format!("error: {message}")));
                self.status = Status::Idle;
                self.approval = None;
                self.scroll_from_bottom = 0;
            }
        }
    }

    pub fn set_models(&mut self, models: Vec<ModelOption>) {
        if !models.is_empty() {
            self.models = models;
        }
    }

    pub fn session_picker_index(&self) -> usize {
        let selected = self
            .session_picker
            .as_ref()
            .map(|picker| picker.selected)
            .unwrap_or(0);
        selected.min(self.sessions.len())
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
            });
        }
        self.messages.last_mut().expect("message pushed above")
    }

    fn handle_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c'))
        {
            if self.is_streaming() && !self.ctrl_c_pending {
                self.ctrl_c_pending = true;
                self.status = Status::Idle;
                if let Some(message) = self.messages.last_mut() {
                    message.streaming = false;
                }
                return vec![Effect::Interrupt];
            }
            self.quit = true;
            return vec![Effect::Quit];
        }
        if self.approval.is_some() {
            return self.handle_approval_key(key);
        }
        if self.session_picker.is_some() {
            return self.handle_session_picker_key(key);
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('b'))
            && self.model_picker.is_none()
        {
            self.sidebar_open = !self.sidebar_open;
            return Vec::new();
        }
        if self.model_picker.is_some() {
            return self.handle_picker_key(key);
        }
        if self.help_open {
            self.help_open = false;
            return Vec::new();
        }
        if self.palette_active() {
            return self.handle_palette_key(key);
        }
        self.ctrl_c_pending = false;
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('l'))
        {
            self.messages.clear();
            self.info = Some("cleared".to_string());
            return Vec::new();
        }

        match key.code {
            KeyCode::Esc => {
                if !self.input.is_empty() {
                    self.input.clear();
                    self.cursor = 0;
                } else if self.is_streaming() {
                    self.status = Status::Idle;
                    if let Some(message) = self.messages.last_mut() {
                        message.streaming = false;
                    }
                    return vec![Effect::Interrupt];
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
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Focus::Composer => Focus::Transcript,
                    Focus::Transcript => Focus::Composer,
                };
            }
            _ if self.focus == Focus::Composer => {
                return self.handle_composer_key(key);
            }
            _ => return self.handle_transcript_key(key),
        }
        Vec::new()
    }

    fn handle_transcript_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        match key.code {
            KeyCode::Up => self.scroll_up(1),
            KeyCode::Down => self.scroll_down(1),
            KeyCode::PageUp => self.scroll_up(10),
            KeyCode::PageDown => self.scroll_down(10),
            KeyCode::Char('g') => self.scroll_up(usize::MAX / 2),
            KeyCode::Char('G') => self.follow_tail(),
            KeyCode::Char('j') => self.scroll_down(1),
            KeyCode::Char('k') => self.scroll_up(1),
            KeyCode::Char('r') => self.reasoning_expanded = !self.reasoning_expanded,
            KeyCode::Char('t') => self.tools_expanded = !self.tools_expanded,
            KeyCode::Char('?') => self.help_open = true,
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

    fn handle_approval_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(prompt) = self.approval.clone() else {
            return Vec::new();
        };
        let decision = match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => ApprovalDecision::AllowOnce,
            KeyCode::Char('a') | KeyCode::Char('A') => ApprovalDecision::AlwaysAllow,
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => ApprovalDecision::Deny,
            _ => return Vec::new(),
        };
        self.approval = None;
        vec![Effect::Approve {
            request_id: prompt.request_id,
            decision,
        }]
    }

    fn handle_session_picker_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let total = self.sessions.len() + 1;
        let selected = self.session_picker_index();
        match key.code {
            KeyCode::Esc => {
                self.session_picker = None;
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
            KeyCode::Enter => {
                self.session_picker = None;
                if selected == 0 {
                    return vec![Effect::NewSession];
                }
                if let Some(entry) = self.sessions.get(selected - 1) {
                    return vec![Effect::ResumeSession(entry.id.clone())];
                }
            }
            _ => {}
        }
        Vec::new()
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
                    return self.execute_command(name);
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
                    return vec![Effect::SwitchModel { provider, model: id }];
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

    fn execute_command(&mut self, command: &str) -> Vec<Effect> {
        self.input.clear();
        self.cursor = 0;
        self.palette_selected = 0;
        match command {
            "/model" => {
                self.model_picker = Some(ModelPicker {
                    filter: String::new(),
                    selected: 0,
                });
            }
            "/sessions" => {
                self.session_picker = Some(SessionPicker { selected: 0 });
                return vec![Effect::RefreshSessions];
            }
            "/new" => {
                return vec![Effect::NewSession];
            }
            "/clear" => {
                self.messages.clear();
                self.info = Some("cleared".to_string());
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
                        if self.history.last().map(|last| last != &text).unwrap_or(true) {
                            self.history.push(text.clone());
                        }
                        self.history_pos = None;
                        self.input.clear();
                        self.cursor = 0;
                        self.had_user_message = true;
                        self.messages.push(Message {
                            role: Role::User,
                            parts: vec![Part::Text(text.clone())],
                            streaming: false,
                        });
                        self.status = Status::Streaming;
                        self.scroll_from_bottom = 0;
                        return vec![Effect::Submit(text)];
                    }
                }
            }
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.char_len(),
            KeyCode::Char('u') if ctrl => self.clear_line(),
            KeyCode::Char('k') if ctrl => self.kill_to_end(),
            KeyCode::Char('w') if ctrl => self.delete_word_back(),
            KeyCode::Char('h') if ctrl => self.backspace(),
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
        Vec::new()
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
        for (offset, ch) in text.chars().enumerate() {
            chars.insert(pos + offset, ch);
        }
        self.rebuild(chars, pos + text.chars().count());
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
        if self.history.is_empty() {
            return;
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
        if pos + 1 >= self.history.len() {
            self.history_pos = None;
            self.input.clear();
            self.cursor = 0;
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
        let column = cursor - line_start;
        if down {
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
            let target = (next_start + column).min(next_end);
            self.cursor = target;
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
            let target = (prev_start + column).min(prev_end);
            self.cursor = target;
        }
    }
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
    fn ctrl_w_deletes_previous_word() {
        let mut state = TuiState::new();
        typed(&mut state, "fix the build");
        state.apply(ctrl('w'));
        assert_eq!(state.input, "fix the ");
        state.apply(ctrl('w'));
        assert_eq!(state.input, "fix ");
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
    fn transcript_toggles_expand_reasoning_and_tools() {
        let mut state = TuiState::new();
        state.apply(key(KeyCode::Tab));
        assert!(!state.reasoning_expanded);
        state.apply(key(KeyCode::Char('r')));
        assert!(state.reasoning_expanded);
        state.apply(key(KeyCode::Char('t')));
        assert!(state.tools_expanded);
    }

    #[test]
    fn ctrl_b_toggles_sidebar() {
        let mut state = TuiState::new();
        assert!(!state.sidebar_open);
        state.apply(ctrl('b'));
        assert!(state.sidebar_open);
    }

    #[test]
    fn slash_opens_palette_and_filters() {
        let mut state = TuiState::new();
        typed(&mut state, "/");
        assert!(state.palette_active());
        assert_eq!(state.palette_matches().len(), 6);
        typed(&mut state, "he");
        assert_eq!(state.palette_matches().len(), 1);
        assert_eq!(state.palette_matches()[0].0, "/help");
        state.apply(key(KeyCode::Tab));
        assert_eq!(state.input, "/help");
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
        state.apply(Event::App(AppEvent::ReasoningDelta(
            "hard".to_string(),
        )));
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
        state.apply(Event::App(AppEvent::ToolCallProgress("line1\n".to_string())));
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
    fn paste_strips_newlines_into_composer() {
        let mut state = TuiState::new();
        state.apply(Event::Paste("line1\nline2".to_string()));
        assert_eq!(state.input, "line1 line2");
    }

    #[test]
    fn usage_events_update_counters() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::Usage {
            tokens: 1200,
            cost_micros: 30000,
        }));
        assert_eq!(state.tokens, 1200);
        assert_eq!(state.cost_micros, 30000);
    }
}
