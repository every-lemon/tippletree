use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{self as ct_event, Event as CtEvent, KeyEventKind};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use crate::mock::MockFeed;
use crate::state::{Event, TuiState};
use crate::terminal::TerminalGuard;
use crate::ui;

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

pub fn run() -> io::Result<()> {
    let mut guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let result = event_loop(&mut terminal);
    guard.restore();
    result
}

fn event_loop(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    let mut session = Session::new();
    let mut last = Instant::now();
    loop {
        terminal.draw(|frame| ui::draw(frame, &session.state))?;
        let timeout = Duration::from_millis(session.state.frame_timeout_ms());
        if ct_event::poll(timeout)? {
            match ct_event::read()? {
                CtEvent::Key(key) if key.kind == KeyEventKind::Press => {
                    session.apply(Event::Key(key));
                }
                CtEvent::Resize(width, height) => {
                    session.apply(Event::Resize(width, height));
                }
                CtEvent::Paste(text) => {
                    session.apply(Event::Paste(text));
                }
                _ => {}
            }
        }
        let now = Instant::now();
        let dt = now.duration_since(last).as_millis() as u64;
        last = now;
        if dt > 0 {
            session.apply(Event::Tick(dt));
        }
        if session.state.quit {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use crate::state::Status;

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
        assert!(session.state.messages[0].text.contains("Welcome"));

        for ch in "hi".chars() {
            session.apply(key(KeyCode::Char(ch)));
        }
        session.apply(key(KeyCode::Enter));
        for _ in 0..200 {
            session.apply(Event::Tick(45));
        }
        assert_eq!(session.state.messages.len(), 3);
        assert!(session.state.messages[2]
            .text
            .contains("mocked assistant response"));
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
        let before = session.state.last_message().map(|m| m.text.clone());
        for _ in 0..50 {
            session.apply(Event::Tick(45));
        }
        assert_eq!(session.state.last_message().map(|m| m.text.clone()), before);
    }

    #[test]
    fn ctrl_c_sets_quit() {
        let mut session = Session::new();
        session.apply(Event::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
        assert!(session.state.quit);
    }
}
