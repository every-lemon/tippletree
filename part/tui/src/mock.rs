use crate::state::{AppEvent, Effect, Role};

const GREETING: &str = "Welcome to TippleTree. The core is not wired yet, so this transcript is driven by the local mock feed. Type a prompt and press Enter to see it stream.";

const MOCK_REPLY: &str = "This is a mocked assistant response. It streams token by token to exercise the transcript renderer, spinner, and status bar. Once the core protocol lands, these chunks come from the real agent loop.";

#[derive(Debug, Clone)]
enum Step {
    Wait(u64),
    Emit(AppEvent),
}

pub struct MockFeed {
    steps: Vec<Step>,
    index: usize,
    waited_ms: u64,
    greeting_sent: bool,
    turns: usize,
}

impl Default for MockFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl MockFeed {
    pub fn new() -> Self {
        Self {
            steps: Vec::new(),
            index: 0,
            waited_ms: 0,
            greeting_sent: false,
            turns: 0,
        }
    }

    fn greeting_steps() -> Vec<Step> {
        let mut steps = vec![
            Step::Wait(250),
            Step::Emit(AppEvent::MessageStarted(Role::Assistant)),
        ];
        steps.extend(chunk_steps(GREETING, 3));
        steps.push(Step::Emit(AppEvent::MessageCompleted));
        steps.push(Step::Emit(AppEvent::Usage {
            tokens: 48,
            cost_micros: 1200,
        }));
        steps
    }

    pub fn on_effect(&mut self, effect: &Effect) {
        match effect {
            Effect::Submit(text) => {
                self.turns += 1;
                let mut steps = Vec::new();
                if !self.greeting_sent {
                    self.greeting_sent = true;
                }
                steps.push(Step::Emit(AppEvent::MessageStarted(Role::Assistant)));
                let header = format!("[mock] received prompt {:?}. ", summarize(text));
                steps.extend(chunk_steps(&header, 4));
                steps.extend(chunk_steps(MOCK_REPLY, 4));
                steps.push(Step::Emit(AppEvent::MessageCompleted));
                steps.push(Step::Emit(AppEvent::Usage {
                    tokens: 128 + self.turns as u64 * 32,
                    cost_micros: 3200 + self.turns as u64 * 800,
                }));
                self.steps = steps;
                self.index = 0;
                self.waited_ms = 0;
            }
            Effect::Interrupt => {
                self.steps.clear();
                self.index = 0;
                self.waited_ms = 0;
            }
            Effect::Quit => {
                self.steps.clear();
                self.index = 0;
            }
        }
    }

    pub fn tick(&mut self, dt_ms: u64) -> Vec<AppEvent> {
        if !self.greeting_sent && self.steps.is_empty() {
            self.greeting_sent = true;
            self.steps = Self::greeting_steps();
            self.index = 0;
            self.waited_ms = 0;
        }
        let mut events = Vec::new();
        self.waited_ms = self.waited_ms.saturating_add(dt_ms);
        while self.index < self.steps.len() {
            match &self.steps[self.index] {
                Step::Wait(ms) => {
                    if self.waited_ms >= *ms {
                        self.waited_ms -= *ms;
                        self.index += 1;
                    } else {
                        break;
                    }
                }
                Step::Emit(event) => {
                    events.push(event.clone());
                    self.index += 1;
                }
            }
        }
        if self.index >= self.steps.len() {
            self.steps.clear();
            self.index = 0;
        }
        events
    }
}

fn summarize(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() > 40 {
        let head: String = trimmed.chars().take(40).collect();
        format!("{head}…")
    } else {
        trimmed.to_string()
    }
}

fn chunk_steps(text: &str, words_per_chunk: usize) -> Vec<Step> {
    let words: Vec<&str> = text.split_inclusive(' ').collect();
    let mut steps = Vec::new();
    for chunk in words.chunks(words_per_chunk.max(1)) {
        steps.push(Step::Wait(45));
        steps.push(Step::Emit(AppEvent::Delta(chunk.concat())));
    }
    if steps.is_empty() {
        steps.push(Step::Wait(45));
        steps.push(Step::Emit(AppEvent::Delta(String::new())));
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Event, TuiState};

    fn pump(state: &mut TuiState, feed: &mut MockFeed, total_ms: u64, step_ms: u64) {
        let mut elapsed = 0;
        while elapsed < total_ms {
            state.apply(Event::Tick(step_ms));
            for event in feed.tick(step_ms) {
                state.apply(Event::App(event));
            }
            elapsed += step_ms;
        }
    }

    #[test]
    fn greeting_streams_and_completes() {
        let mut state = TuiState::new();
        let mut feed = MockFeed::new();
        pump(&mut state, &mut feed, 4000, 45);
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].role, Role::Assistant);
        assert!(state.messages[0].text.contains("Welcome to TippleTree"));
        assert!(!state.messages[0].streaming);
        assert_eq!(state.status, crate::state::Status::Idle);
        assert!(state.tokens > 0);
    }

    #[test]
    fn greeting_waits_before_emitting() {
        let mut state = TuiState::new();
        let mut feed = MockFeed::new();
        for event in feed.tick(50) {
            state.apply(Event::App(event));
        }
        assert!(state.messages.is_empty());
    }

    #[test]
    fn submit_effect_starts_a_mock_reply() {
        let mut state = TuiState::new();
        let mut feed = MockFeed::new();
        pump(&mut state, &mut feed, 1000, 45);
        state.apply(Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('h'),
            crossterm::event::KeyModifiers::NONE,
        )));
        for _ in 0..4 {
            state.apply(Event::Key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char('i'),
                crossterm::event::KeyModifiers::NONE,
            )));
        }
        let effects = state.apply(Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        )));
        for effect in &effects {
            feed.on_effect(effect);
        }
        pump(&mut state, &mut feed, 5000, 45);
        assert_eq!(state.messages.len(), 3);
        assert_eq!(state.messages[1].role, Role::User);
        assert_eq!(state.messages[1].text, "hiiii");
        assert!(state.messages[2].text.contains("mocked assistant response"));
        assert!(state.messages[2].text.contains("hiiii"));
        assert_eq!(state.status, crate::state::Status::Idle);
    }

    #[test]
    fn interrupt_cancels_pending_steps() {
        let mut feed = MockFeed::new();
        feed.tick(45);
        feed.on_effect(&Effect::Submit("x".to_string()));
        let first = feed.tick(10);
        assert!(!first.is_empty());
        feed.on_effect(&Effect::Interrupt);
        assert!(feed.tick(1000).is_empty());
    }
}
