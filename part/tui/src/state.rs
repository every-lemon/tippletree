use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub const SPINNER_FRAMES: [&str; 10] = [
    "⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏",
];

pub const SPINNER_FRAME_MS: u64 = 80;
pub const CURSOR_BLINK_MS: u64 = 500;
pub const SHIMMER_PERIOD_MS: u64 = 2000;
pub const ACTIVE_FRAME_MS: u64 = 33;
pub const IDLE_FRAME_MS: u64 = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    Tool,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub text: String,
    pub streaming: bool,
}

impl Message {
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Self {
            role,
            text: text.into(),
            streaming: false,
        }
    }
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
pub enum AppEvent {
    MessageStarted(Role),
    Delta(String),
    MessageCompleted,
    Usage { tokens: u64, cost_micros: u64 },
    Info(String),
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
}

pub struct TuiState {
    pub messages: Vec<Message>,
    pub input: String,
    pub focus: Focus,
    pub sidebar_open: bool,
    pub scroll_from_bottom: usize,
    pub status: Status,
    pub model: String,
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
            focus: Focus::Composer,
            sidebar_open: false,
            scroll_from_bottom: 0,
            status: Status::Idle,
            model: "claude-sonnet".to_string(),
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

    pub fn apply(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Tick(dt) => {
                self.elapsed_ms = self.elapsed_ms.saturating_add(dt);
                Vec::new()
            }
            Event::Key(key) => self.handle_key(key),
            Event::Paste(text) => {
                if self.focus == Focus::Composer {
                    self.input.push_str(&text.replace(['\r', '\n'], " "));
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
                    text: String::new(),
                    streaming: role == Role::Assistant || role == Role::Tool,
                });
                self.scroll_from_bottom = 0;
            }
            AppEvent::Delta(text) => {
                if let Some(message) = self.messages.last_mut() {
                    message.text.push_str(&text);
                    message.streaming = true;
                } else {
                    self.messages.push(Message {
                        role: Role::Assistant,
                        text,
                        streaming: true,
                    });
                }
                self.status = Status::Streaming;
                self.scroll_from_bottom = 0;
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
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c'))
        {
            self.quit = true;
            return vec![Effect::Quit];
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('b'))
        {
            self.sidebar_open = !self.sidebar_open;
            return Vec::new();
        }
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
            KeyCode::Up => self.scroll_up(1),
            KeyCode::Down => self.scroll_down(1),
            KeyCode::PageUp => self.scroll_up(10),
            KeyCode::PageDown => self.scroll_down(10),
            KeyCode::Char('g') if self.focus == Focus::Transcript => self.scroll_up(usize::MAX / 2),
            KeyCode::Char('G') if self.focus == Focus::Transcript => self.follow_tail(),
            KeyCode::Char('j') if self.focus == Focus::Transcript => self.scroll_down(1),
            KeyCode::Char('k') if self.focus == Focus::Transcript => self.scroll_up(1),
            KeyCode::Enter => {
                if self.focus == Focus::Composer && !self.is_streaming() {
                    let text = self.input.trim().to_string();
                    if !text.is_empty() {
                        self.input.clear();
                        self.had_user_message = true;
                        self.messages.push(Message::new(Role::User, text.clone()));
                        self.status = Status::Streaming;
                        self.scroll_from_bottom = 0;
                        return vec![Effect::Submit(text)];
                    }
                }
            }
            KeyCode::Backspace => {
                if self.focus == Focus::Composer {
                    self.input.pop();
                }
            }
            KeyCode::Char(ch)
                if self.focus == Focus::Composer
                    && !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.input.push(ch);
            }
            _ => {}
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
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
        state.apply(key(KeyCode::Backspace));
        assert_eq!(state.input, "hi ther");
    }

    #[test]
    fn enter_submits_and_marks_user_message() {
        let mut state = TuiState::new();
        typed(&mut state, "hello");
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::Submit("hello".to_string())]);
        assert_eq!(state.input, "");
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].role, Role::User);
        assert_eq!(state.status, Status::Streaming);
        assert!(state.had_user_message);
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
    fn ctrl_b_toggles_sidebar() {
        let mut state = TuiState::new();
        assert!(!state.sidebar_open);
        state.apply(ctrl('b'));
        assert!(state.sidebar_open);
    }

    #[test]
    fn app_events_stream_into_the_last_message() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("Hello".to_string())));
        state.apply(Event::App(AppEvent::Delta(", world".to_string())));
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].text, "Hello, world");
        assert!(state.messages[0].streaming);
        assert!(state.is_streaming());
        state.apply(Event::App(AppEvent::MessageCompleted));
        assert!(!state.messages[0].streaming);
        assert!(!state.is_streaming());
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
