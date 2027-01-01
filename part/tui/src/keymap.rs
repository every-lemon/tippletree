use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub code: KeyCode,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Chord {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut key: Option<String> = None;
        let parts: Vec<&str> = text
            .split('+')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.is_empty() {
            return Err("empty key chord".to_string());
        }
        for part in parts {
            let lower = part.to_ascii_lowercase();
            match lower.as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" | "opt" | "option" => alt = true,
                "shift" => shift = true,
                "plus" => key = Some("+".to_string()),
                _ => {
                    if key.is_some() {
                        return Err(format!("unexpected key part `{part}` in chord `{text}`"));
                    }
                    key = Some(lower);
                }
            }
        }
        let key = key.ok_or_else(|| format!("missing key in chord `{text}`"))?;
        let code = match key.as_str() {
            "enter" | "return" => KeyCode::Enter,
            "esc" | "escape" => KeyCode::Esc,
            "tab" => KeyCode::Tab,
            "backtab" => KeyCode::BackTab,
            "backspace" => KeyCode::Backspace,
            "delete" | "del" => KeyCode::Delete,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" | "pgup" => KeyCode::PageUp,
            "pagedown" | "pgdn" => KeyCode::PageDown,
            "space" => KeyCode::Char(' '),
            "," => KeyCode::Char(','),
            "?" => KeyCode::Char('?'),
            "/" => KeyCode::Char('/'),
            single if single.chars().count() == 1 => {
                let ch = single
                    .chars()
                    .next()
                    .ok_or_else(|| format!("unknown key `{single}`"))?;
                if shift && ch.is_ascii_alphabetic() {
                    KeyCode::Char(ch.to_ascii_uppercase())
                } else {
                    KeyCode::Char(ch)
                }
            }
            other => return Err(format!("unknown key `{other}`")),
        };
        Ok(Self {
            code,
            ctrl,
            alt,
            shift,
        })
    }

    pub fn matches(&self, key: &KeyEvent) -> bool {
        let code_matches = match (self.code, key.code) {
            (KeyCode::Char(expected), KeyCode::Char(actual)) => {
                expected.eq_ignore_ascii_case(&actual)
            }
            (KeyCode::Char(expected), _) if expected.is_ascii_uppercase() => {
                matches!(key.code, KeyCode::Char(ch) if ch.eq_ignore_ascii_case(&expected))
            }
            (expected, actual) => expected == actual,
        };
        if !code_matches {
            return false;
        }
        let key_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let key_alt = key.modifiers.contains(KeyModifiers::ALT);
        let key_shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if self.ctrl != key_ctrl || self.alt != key_alt {
            return false;
        }
        self.shift == key_shift
    }

    pub fn display(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("ctrl".to_string());
        }
        if self.alt {
            parts.push("alt".to_string());
        }
        if self.shift {
            parts.push("shift".to_string());
        }
        let key = match self.code {
            KeyCode::Enter => "enter".to_string(),
            KeyCode::Esc => "esc".to_string(),
            KeyCode::Tab => "tab".to_string(),
            KeyCode::BackTab => "backtab".to_string(),
            KeyCode::Backspace => "backspace".to_string(),
            KeyCode::Delete => "delete".to_string(),
            KeyCode::Up => "up".to_string(),
            KeyCode::Down => "down".to_string(),
            KeyCode::Left => "left".to_string(),
            KeyCode::Right => "right".to_string(),
            KeyCode::Home => "home".to_string(),
            KeyCode::End => "end".to_string(),
            KeyCode::PageUp => "pageup".to_string(),
            KeyCode::PageDown => "pagedown".to_string(),
            KeyCode::Char(' ') => "space".to_string(),
            KeyCode::Char(ch) => ch.to_ascii_lowercase().to_string(),
            other => format!("{other:?}").to_ascii_lowercase(),
        };
        parts.push(key);
        parts.join("+")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Quit,
    Leader,
    CommandPalette,
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    ToggleSidebar,
    CycleAgent,
    CopyLastReply,
    ExplainSelection,
    Find,
    WorkspaceSearch,
    Settings,
    ClearTranscript,
    FocusToggle,
    ExpandReasoning,
    ExpandTools,
    ExpandSubagents,
    VisualMode,
    CopyCode,
    Help,
    FilesTab,
    DiffTab,
    TodoTab,
    UsageTab,
    GitTab,
    SessionsTab,
    JobsTab,
    OpenFile,
}

pub struct ActionSpec {
    pub action: Action,
    pub name: &'static str,
    pub default: &'static str,
    pub description: &'static str,
}

pub const ACTIONS: [ActionSpec; 30] = [
    ActionSpec { action: Action::Quit, name: "quit", default: "ctrl+c", description: "Cancel streaming turn or quit" },
    ActionSpec { action: Action::Leader, name: "leader", default: "ctrl+x", description: "Leader prefix: p palette, m model, n new, s sessions, a agent, b sidebar, t theme, ? help" },
    ActionSpec { action: Action::CommandPalette, name: "command_palette", default: "ctrl+p", description: "Open the command palette" },
    ActionSpec { action: Action::NewTab, name: "new_tab", default: "ctrl+t", description: "Open a new session tab" },
    ActionSpec { action: Action::CloseTab, name: "close_tab", default: "ctrl+w", description: "Close the current tab" },
    ActionSpec { action: Action::NextTab, name: "next_tab", default: "ctrl+tab", description: "Switch to the next tab" },
    ActionSpec { action: Action::PrevTab, name: "prev_tab", default: "ctrl+shift+tab", description: "Switch to the previous tab" },
    ActionSpec { action: Action::ToggleSidebar, name: "toggle_sidebar", default: "ctrl+b", description: "Show or hide the sidebar" },
    ActionSpec { action: Action::CycleAgent, name: "cycle_agent", default: "ctrl+g", description: "Cycle agent modes" },
    ActionSpec { action: Action::CopyLastReply, name: "copy_last_reply", default: "ctrl+shift+y", description: "Copy the last assistant reply" },
    ActionSpec { action: Action::ExplainSelection, name: "explain_selection", default: "ctrl+shift+e", description: "Explain selected text, the composer draft, or the last command" },
    ActionSpec { action: Action::Find, name: "find", default: "ctrl+f", description: "Search the transcript" },
    ActionSpec { action: Action::WorkspaceSearch, name: "workspace_search", default: "ctrl+shift+f", description: "Search workspace files" },
    ActionSpec { action: Action::Settings, name: "settings", default: "ctrl+,", description: "Open settings overlay" },
    ActionSpec { action: Action::ClearTranscript, name: "clear_transcript", default: "ctrl+l", description: "Clear the visible transcript" },
    ActionSpec { action: Action::FocusToggle, name: "focus_toggle", default: "tab", description: "Toggle composer/transcript focus" },
    ActionSpec { action: Action::ExpandReasoning, name: "expand_reasoning", default: "r", description: "Toggle reasoning expansion in transcript" },
    ActionSpec { action: Action::ExpandTools, name: "expand_tools", default: "t", description: "Toggle tool card expansion in transcript" },
    ActionSpec { action: Action::ExpandSubagents, name: "expand_subagents", default: "s", description: "Toggle subagent expansion in transcript" },
    ActionSpec { action: Action::VisualMode, name: "visual_mode", default: "v", description: "Enter visual copy mode" },
    ActionSpec { action: Action::CopyCode, name: "copy_code", default: "c", description: "Copy the last code block" },
    ActionSpec { action: Action::Help, name: "help", default: "?", description: "Show keybinding help" },
    ActionSpec { action: Action::FilesTab, name: "files_tab", default: "1", description: "Show Files panel tab" },
    ActionSpec { action: Action::DiffTab, name: "diff_tab", default: "2", description: "Show Diff panel tab" },
    ActionSpec { action: Action::TodoTab, name: "todo_tab", default: "3", description: "Show Todo panel tab" },
    ActionSpec { action: Action::UsageTab, name: "usage_tab", default: "4", description: "Show Usage panel tab" },
    ActionSpec { action: Action::GitTab, name: "git_tab", default: "5", description: "Show Git panel tab" },
    ActionSpec { action: Action::SessionsTab, name: "sessions_tab", default: "6", description: "Show Sessions panel tab" },
    ActionSpec { action: Action::JobsTab, name: "jobs_tab", default: "7", description: "Show Jobs panel tab" },
    ActionSpec { action: Action::OpenFile, name: "open_file", default: "o", description: "Open selected transcript file reference" },
];

#[derive(Debug, Clone)]
pub struct Keymap {
    bindings: Vec<(Action, Chord)>,
    pub warnings: Vec<String>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::from_config(&BTreeMap::new())
    }
}

impl Keymap {
    pub fn from_config(overrides: &BTreeMap<String, String>) -> Self {
        let mut bindings: Vec<(Action, Chord)> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        for spec in ACTIONS.iter() {
            if let Ok(chord) = Chord::parse(spec.default) {
                bindings.push((spec.action, chord));
            }
        }
        for (name, text) in overrides {
            let Some(spec) = ACTIONS.iter().find(|spec| spec.name == name) else {
                warnings.push(format!("unknown keybinding action `{name}` ignored"));
                continue;
            };
            let chord = match Chord::parse(text) {
                Ok(chord) => chord,
                Err(err) => {
                    warnings.push(format!("invalid key chord for `{name}`: {err}"));
                    continue;
                }
            };
            if let Some((existing, _)) = bindings
                .iter()
                .find(|(bound_action, bound)| *bound == chord && *bound_action != spec.action)
            {
                let existing_name = ACTIONS
                    .iter()
                    .find(|spec| spec.action == *existing)
                    .map(|spec| spec.name)
                    .unwrap_or("?");
                warnings.push(format!(
                    "key chord `{}` for `{name}` conflicts with `{existing_name}`; keeping `{existing_name}`",
                    chord.display()
                ));
                continue;
            }
            bindings.retain(|(bound_action, _)| *bound_action != spec.action);
            bindings.push((spec.action, chord));
        }
        Self { bindings, warnings }
    }

    pub fn matches(&self, action: Action, key: &KeyEvent) -> bool {
        self.bindings
            .iter()
            .any(|(bound_action, chord)| *bound_action == action && chord.matches(key))
    }

    pub fn chord_for(&self, action: Action) -> Option<Chord> {
        self.bindings
            .iter()
            .find(|(bound_action, _)| *bound_action == action)
            .map(|(_, chord)| *chord)
    }

    pub fn display_for(&self, action: Action) -> String {
        self.chord_for(action)
            .map(|chord| chord.display())
            .unwrap_or_else(|| "(unbound)".to_string())
    }

    pub fn rows(&self) -> Vec<(&'static str, String, &'static str)> {
        ACTIONS
            .iter()
            .map(|spec| (spec.name, self.display_for(spec.action), spec.description))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chords_with_modifiers_and_keys() {
        let chord = Chord::parse("ctrl+p").unwrap();
        assert_eq!(chord.code, KeyCode::Char('p'));
        assert!(chord.ctrl);
        assert!(!chord.alt);
        assert_eq!(chord.display(), "ctrl+p");
        let chord = Chord::parse("ctrl+shift+tab").unwrap();
        assert_eq!(chord.code, KeyCode::Tab);
        assert!(chord.ctrl && chord.shift);
        let chord = Chord::parse("alt+enter").unwrap();
        assert_eq!(chord.code, KeyCode::Enter);
        assert!(chord.alt);
        let chord = Chord::parse("ctrl+,").unwrap();
        assert_eq!(chord.code, KeyCode::Char(','));
        assert!(Chord::parse("ctrl+").is_err());
        assert!(Chord::parse("ctrl+nope").is_err());
    }

    #[test]
    fn matches_key_events() {
        let chord = Chord::parse("ctrl+p").unwrap();
        let event = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert!(chord.matches(&event));
        let plain = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE);
        assert!(!chord.matches(&plain));
        let shift = Chord::parse("ctrl+shift+f").unwrap();
        let event = KeyEvent::new(
            KeyCode::Char('F'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        assert!(shift.matches(&event));
    }

    #[test]
    fn overrides_remap_actions_and_warn_on_unknown_or_invalid() {
        let mut overrides = BTreeMap::new();
        overrides.insert("quit".to_string(), "ctrl+q".to_string());
        overrides.insert("new_tab".to_string(), "ctrl+n".to_string());
        overrides.insert("mystery".to_string(), "ctrl+m".to_string());
        overrides.insert("find".to_string(), "ctrl+bogus".to_string());
        let keymap = Keymap::from_config(&overrides);
        let quit = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
        let old_quit = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(keymap.matches(Action::Quit, &quit));
        assert!(!keymap.matches(Action::Quit, &old_quit));
        assert_eq!(keymap.display_for(Action::NewTab), "ctrl+n");
        assert!(keymap.warnings.iter().any(|w| w.contains("mystery")));
        assert!(keymap.warnings.iter().any(|w| w.contains("find")));
        assert_eq!(keymap.display_for(Action::Find), "ctrl+f");
    }

    #[test]
    fn conflicting_chords_keep_the_first_binding() {
        let mut overrides = BTreeMap::new();
        overrides.insert("new_tab".to_string(), "ctrl+p".to_string());
        let keymap = Keymap::from_config(&overrides);
        let event = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert!(keymap.matches(Action::CommandPalette, &event));
        assert!(!keymap.matches(Action::NewTab, &event));
        assert!(keymap.warnings.iter().any(|w| w.contains("conflicts")));
    }
}
