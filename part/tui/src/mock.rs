use crate::state::{AppEvent, Effect, Role};

const GREETING: &str = "Welcome to Tipple. The core is not wired yet, so this transcript is driven by the local mock feed. Type a prompt and press Enter, or open `/` for the command palette.";

const MOCK_REPLY: &str = "Here is the mocked plan for your prompt:\n\n## Steps\n- Read the file and check the layout\n- Run `cargo test` to verify the change\n\n```rust\nfn main() {\n    let answer = 42;\n    println!(\"answer = {}\", answer);\n}\n```\n\nOnce the core protocol lands, these chunks come from the real agent loop.";

const REASONING: &str = "The user sent a prompt through the mock feed. I should show a reasoning block, then stream a tool call and a markdown answer with a code block.";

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
        steps.extend(chunk_steps(GREETING, 3, false));
        steps.push(Step::Emit(AppEvent::MessageCompleted));
        steps.push(Step::Emit(AppEvent::Usage {
            input_tokens: 32,
            output_tokens: 16,
            cost_micros: 1200,
        }));
        steps
    }

    fn reply_steps(turn: usize, prompt: &str) -> Vec<Step> {
        let mut steps = vec![Step::Emit(AppEvent::MessageStarted(Role::Assistant))];
        steps.push(Step::Emit(AppEvent::SubagentEvent {
            subagent_id: "plan".to_string(),
            text: "inspecting the workspace...".to_string(),
        }));
        steps.extend(chunk_steps(REASONING, 4, true));
        steps.push(Step::Emit(AppEvent::ToolCallStarted {
            name: "read_file".to_string(),
            summary: "part/tui/src/ui.rs".to_string(),
        }));
        steps.push(Step::Wait(120));
        steps.push(Step::Emit(AppEvent::ToolCallProgress(
            "   1  use tipple_term::Buffer;\n".to_string(),
        )));
        steps.push(Step::Wait(80));
        steps.push(Step::Emit(AppEvent::ToolCallProgress(
            "   2  use crate::state::TuiState;\n".to_string(),
        )));
        steps.push(Step::Wait(120));
        steps.push(Step::Emit(AppEvent::ToolCallCompleted { ok: true }));
        steps.push(Step::Emit(AppEvent::ToolCallStarted {
            name: "cargo test".to_string(),
            summary: format!("turn {}", turn + 1),
        }));
        steps.push(Step::Wait(160));
        steps.push(Step::Emit(AppEvent::ToolCallProgress(
            "test result: ok. 42 passed; 0 failed\n".to_string(),
        )));
        steps.push(Step::Wait(120));
        steps.push(Step::Emit(AppEvent::ToolCallCompleted {
            ok: turn % 3 != 2,
        }));
        steps.push(Step::Emit(AppEvent::Delta(format!(
            "> prompt: {}\n\n",
            summarize(prompt)
        ))));
        steps.extend(chunk_steps(MOCK_REPLY, 3, false));
        steps.push(Step::Emit(AppEvent::Compacted { saved_tokens: 640 }));
        steps.push(Step::Emit(AppEvent::MessageCompleted));
        steps.push(Step::Emit(AppEvent::Usage {
            input_tokens: 96 + turn as u64 * 24,
            output_tokens: 32 + turn as u64 * 8,
            cost_micros: 3200 + turn as u64 * 800,
        }));
        steps
    }

    pub fn on_effect(&mut self, effect: &Effect) {
        match effect {
            Effect::SubmitTemplate(input) => self.on_effect(&Effect::Submit(input.clone())),
            Effect::Submit(text) => {
                self.steps = Self::reply_steps(self.turns, text);
                self.turns += 1;
                self.index = 0;
                self.waited_ms = 0;
            }
            Effect::UndoLast => {
                self.steps = vec![Step::Emit(AppEvent::Info(
                    "no checkpoints to undo".to_string(),
                ))];
                self.index = 0;
                self.waited_ms = 0;
            }
            Effect::Compact | Effect::CompactPreview | Effect::CompactWithSummary(_) => {
                self.steps = vec![Step::Emit(AppEvent::Info("nothing to compact".to_string()))];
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
            _ => {}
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

fn chunk_steps(text: &str, words_per_chunk: usize, reasoning: bool) -> Vec<Step> {
    let words: Vec<&str> = text.split_inclusive(' ').collect();
    let mut steps = Vec::new();
    for chunk in words.chunks(words_per_chunk.max(1)) {
        steps.push(Step::Wait(45));
        let piece = chunk.concat();
        let event = if reasoning {
            AppEvent::ReasoningDelta(piece)
        } else {
            AppEvent::Delta(piece)
        };
        steps.push(Step::Emit(event));
    }
    if steps.is_empty() {
        steps.push(Step::Wait(45));
        let event = if reasoning {
            AppEvent::ReasoningDelta(String::new())
        } else {
            AppEvent::Delta(String::new())
        };
        steps.push(Step::Emit(event));
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Event, Status, TuiState};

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
        assert!(state.messages[0].text().contains("Welcome to Tipple"));
        assert!(!state.messages[0].streaming);
        assert_eq!(state.status, Status::Idle);
        assert!(state.tokens() > 0);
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
    fn submit_streams_reasoning_tools_and_markdown() {
        let mut state = TuiState::new();
        let mut feed = MockFeed::new();
        pump(&mut state, &mut feed, 1000, 45);
        for ch in "hello".chars() {
            state.apply(Event::Key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(ch),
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
        pump(&mut state, &mut feed, 6000, 45);
        assert_eq!(state.messages.len(), 4);
        assert_eq!(state.messages[3].role, Role::Divider);
        assert_eq!(state.messages[1].role, Role::User);
        assert_eq!(state.messages[1].text(), "hello");
        let reply = &state.messages[2];
        assert!(!reply.reasoning().is_empty());
        let tools = reply.tools();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "read_file");
        assert!(tools[0].output.contains("tipple_term"));
        assert_eq!(tools[1].name, "cargo test");
        assert!(reply.text().contains("mocked plan"));
        assert!(reply.text().contains("```rust"));
        assert_eq!(state.status, Status::Idle);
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
