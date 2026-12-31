use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{self as ct_event, Event as CtEvent, KeyEventKind};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use crate::core::{CoreCommand, CoreRuntime};
use crate::mock::MockFeed;
use crate::state::{Effect, Event, TuiState};
use crate::terminal::TerminalGuard;
use crate::ui;

pub enum Backend {
    Core(CoreRuntime),
    Mock(MockFeed),
}

impl Backend {
    pub fn launch() -> Self {
        match tipple_config::load() {
            Ok(config) => match CoreRuntime::start(config) {
                Ok(runtime) => Backend::Core(runtime),
                Err(_) => Backend::Mock(MockFeed::new()),
            },
            Err(_) => Backend::Mock(MockFeed::new()),
        }
    }

    pub fn is_core(&self) -> bool {
        matches!(self, Backend::Core(_))
    }

    pub fn dispatch(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match self {
                Backend::Mock(feed) => feed.on_effect(&effect),
                Backend::Core(runtime) => {
                    let command = match effect {
                        Effect::Quit => CoreCommand::Quit,
                        Effect::Submit(text) => CoreCommand::Submit(text),
                        Effect::Interrupt => CoreCommand::Cancel,
                        Effect::Approve {
                            request_id,
                            decision,
                        } => CoreCommand::Approve {
                            request_id,
                            decision,
                        },
                        Effect::SwitchModel { provider, model } => {
                            CoreCommand::SwitchModel { provider, model }
                        }
                        Effect::NewSession => CoreCommand::NewSession,
                        Effect::ResumeSession(id) => CoreCommand::ResumeSession(id),
                        Effect::RefreshSessions => CoreCommand::RefreshSessions,
                    };
                    runtime.send(command);
                }
            }
        }
    }

    pub fn drain(&mut self, state: &mut TuiState) {
        match self {
            Backend::Mock(_) => {}
            Backend::Core(runtime) => {
                while let Some(event) = runtime.try_recv() {
                    state.apply(Event::App(event));
                }
            }
        }
    }

    pub fn tick(&mut self, state: &mut TuiState, dt: u64) {
        if let Backend::Mock(feed) = self {
            state.apply(Event::Tick(dt));
            for event in feed.tick(dt) {
                state.apply(Event::App(event));
            }
        } else {
            state.apply(Event::Tick(dt));
        }
    }

    pub fn shutdown(&mut self) {
        if let Backend::Core(runtime) = self {
            runtime.shutdown();
        }
    }
}

pub struct Session {
    pub state: TuiState,
    pub feed: MockFeed,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            state: TuiState::new(),
            feed: MockFeed::new(),
        }
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Tick(dt) => {
                self.state.apply(Event::Tick(dt));
                for app_event in self.feed.tick(dt) {
                    self.state.apply(Event::App(app_event));
                }
            }
            other => {
                let effects = self.state.apply(other);
                for effect in &effects {
                    self.feed.on_effect(effect);
                }
            }
        }
    }
}

pub fn drive(state: &mut TuiState, backend: &mut Backend, event: Event) {
    let effects = state.apply(event);
    backend.dispatch(effects);
    backend.drain(state);
}

pub fn run() -> io::Result<()> {
    let mut guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let result = event_loop(&mut terminal);
    guard.restore();
    result
}

fn event_loop(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    let mut state = TuiState::new();
    let mut backend = Backend::launch();
    backend.drain(&mut state);
    let mut last = Instant::now();
    loop {
        terminal.draw(|frame| ui::draw(frame, &state))?;
        let timeout = Duration::from_millis(state.frame_timeout_ms());
        if ct_event::poll(timeout)? {
            match ct_event::read()? {
                CtEvent::Key(key) if key.kind == KeyEventKind::Press => {
                    drive(&mut state, &mut backend, Event::Key(key));
                }
                CtEvent::Resize(width, height) => {
                    drive(&mut state, &mut backend, Event::Resize(width, height));
                }
                CtEvent::Paste(text) => {
                    drive(&mut state, &mut backend, Event::Paste(text));
                }
                _ => {}
            }
        }
        backend.drain(&mut state);
        let now = Instant::now();
        let dt = now.duration_since(last).as_millis() as u64;
        last = now;
        if dt > 0 {
            backend.tick(&mut state, dt);
        }
        if state.quit {
            backend.shutdown();
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AppEvent, ApprovalDecision, Status};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn full_session_streams_greeting_then_reply() {
        let mut session = Session::new();
        for _ in 0..100 {
            session.apply(Event::Tick(45));
        }
        assert_eq!(session.state.messages.len(), 1);
        assert!(session.state.messages[0].text().contains("Welcome"));

        for ch in "hi".chars() {
            session.apply(key(KeyCode::Char(ch)));
        }
        session.apply(key(KeyCode::Enter));
        for _ in 0..200 {
            session.apply(Event::Tick(45));
        }
        assert_eq!(session.state.messages.len(), 3);
        assert!(session.state.messages[2]
            .text()
            .contains("mocked plan"));
        assert_eq!(session.state.status, Status::Idle);
    }

    #[test]
    fn escape_interrupts_and_stops_streaming() {
        let mut session = Session::new();
        session.apply(Event::Tick(45));
        for ch in "go".chars() {
            session.apply(key(KeyCode::Char(ch)));
        }
        session.apply(key(KeyCode::Enter));
        session.apply(Event::Tick(60));
        assert!(session.state.is_streaming());
        session.apply(key(KeyCode::Esc));
        assert!(!session.state.is_streaming());
        let before = session.state.last_message().map(|m| m.text());
        for _ in 0..50 {
            session.apply(Event::Tick(45));
        }
        assert_eq!(session.state.last_message().map(|m| m.text()), before);
    }

    #[test]
    fn ctrl_c_twice_exits_while_streaming() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::MessageStarted(crate::state::Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta("partial".to_string())));
        let effects = state.apply(Event::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
        assert_eq!(effects, vec![Effect::Interrupt]);
        assert!(!state.quit);
        let effects = state.apply(Event::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
        assert_eq!(effects, vec![Effect::Quit]);
        assert!(state.quit);
    }

    #[test]
    fn approval_overlay_effects_map_to_commands() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::PermissionRequested {
            request_id: 7,
            tool: "shell".to_string(),
            input: "{\"command\":\"ls\"}".to_string(),
        }));
        assert!(state.approval.is_some());
        let effects = state.apply(key(KeyCode::Char('a')));
        assert_eq!(
            effects,
            vec![Effect::Approve {
                request_id: 7,
                decision: ApprovalDecision::AlwaysAllow
            }]
        );
        assert!(state.approval.is_none());
    }

    #[test]
    fn session_picker_enter_emits_resume_effect() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![
            crate::state::SessionEntry {
                id: "abc".to_string(),
                model: "m".to_string(),
                messages: 2,
                updated_at: 10,
            },
        ])));
        state.session_picker = Some(crate::state::SessionPicker { selected: 0 });
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::NewSession]);
        state.session_picker = Some(crate::state::SessionPicker { selected: 1 });
        let effects = state.apply(key(KeyCode::Enter));
        assert_eq!(effects, vec![Effect::ResumeSession("abc".to_string())]);
    }
}
