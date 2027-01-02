use tipple_term::{Attrs, Buffer, Cell, Color};

use crate::canvas::Frame;
use crate::i18n::Language;
use crate::state::{
    AppEvent, DiffLine, Event, FileEntry, Message, Part, Role, SideTab, TodoItem, ToolCall,
    ToolStatus, TuiState,
};
use crate::ui;

pub const WIDTH: u16 = 100;
pub const HEIGHT: u16 = 30;

pub fn render_buffer(state: &mut TuiState, width: u16, height: u16) -> Buffer {
    let mut buffer = Buffer::new(width as usize, height as usize);
    let mut frame = Frame::new(&mut buffer);
    ui::draw(&mut frame, state);
    buffer
}

pub fn render_text(state: &mut TuiState, width: u16, height: u16) -> String {
    let buffer = render_buffer(state, width, height);
    let text = ui::buffer_text(&buffer);
    text.lines()
        .map(|line| line.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn render_ansi(state: &mut TuiState, width: u16, height: u16) -> String {
    let buffer = render_buffer(state, width, height);
    ansi_text(&buffer)
}

fn ansi_text(buffer: &Buffer) -> String {
    let mut out = String::new();
    let width = buffer.width();
    if width == 0 {
        return out;
    }
    for y in 0..buffer.height() {
        let row: Vec<Cell> = (0..width)
            .map(|x| buffer.cell(x, y).unwrap_or_default())
            .collect();
        let end = row
            .iter()
            .rposition(|cell| {
                cell.ch != ' '
                    || cell.fg != Color::Default
                    || cell.bg != Color::Default
                    || !cell.attrs.is_empty()
            })
            .map(|index| index + 1)
            .unwrap_or(0);
        let mut current: Option<(Color, Color, Attrs)> = None;
        for cell in row.iter().take(end) {
            if cell.width == 0 {
                continue;
            }
            let style = (cell.fg, cell.bg, cell.attrs);
            if current != Some(style) {
                out.push_str("\x1b[0m");
                out.push_str(&sgr(cell.fg, cell.bg, cell.attrs));
                current = Some(style);
            }
            out.push(cell.ch);
            for mark in cell.combining() {
                out.push(*mark);
            }
            if cell.width == 2 {
                out.push(' ');
            }
        }
        if current.is_some() {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
    }
    out
}

fn sgr(fg: Color, bg: Color, attrs: Attrs) -> String {
    let mut codes: Vec<String> = Vec::new();
    if attrs.bold {
        codes.push("1".to_string());
    }
    if attrs.dim {
        codes.push("2".to_string());
    }
    if attrs.italic {
        codes.push("3".to_string());
    }
    if attrs.underline {
        codes.push("4".to_string());
    }
    if attrs.blink {
        codes.push("5".to_string());
    }
    if attrs.reverse {
        codes.push("7".to_string());
    }
    if attrs.hidden {
        codes.push("8".to_string());
    }
    if attrs.strikethrough {
        codes.push("9".to_string());
    }
    if let Some(code) = color_code(fg, true) {
        codes.push(code);
    }
    if let Some(code) = color_code(bg, false) {
        codes.push(code);
    }
    if codes.is_empty() {
        String::new()
    } else {
        format!("\x1b[{}m", codes.join(";"))
    }
}

fn color_code(color: Color, foreground: bool) -> Option<String> {
    let base = if foreground { 38 } else { 48 };
    match color {
        Color::Default => None,
        Color::Indexed(index) => Some(format!("{base};5;{index}")),
        Color::Rgb(r, g, b) => Some(format!("{base};2;{r};{g};{b}")),
    }
}

pub fn screens() -> Vec<(&'static str, fn() -> TuiState)> {
    vec![
        ("welcome", welcome),
        ("transcript", transcript),
        ("composer", composer),
        ("commands", commands),
        ("sidebar", sidebar),
        ("settings", settings),
    ]
}

pub fn captures() -> Vec<(&'static str, fn() -> TuiState)> {
    vec![("welcome", welcome), ("transcript", transcript)]
}

fn base() -> TuiState {
    let mut state = TuiState::new();
    state.no_color = false;
    state.screen_reader = false;
    state.reduced_motion = true;
    state.language = Language::En;
    state.set_theme("tippletree");
    state.cwd = "/home/dev/tippletree".to_string();
    state.git_branch = Some("main".to_string());
    state.git_dirty = 2;
    state.apply(Event::Tick(1_000));
    state
}

fn chat_state() -> TuiState {
    let mut state = base();
    state.had_user_message = true;
    state.apply(Event::App(AppEvent::Usage {
        input_tokens: 12_840,
        output_tokens: 2_310,
        cost_micros: 18_600,
    }));
    state.apply(Event::App(AppEvent::ContextUsage {
        used_tokens: 15_150,
        window_tokens: 200_000,
    }));
    state
}

fn welcome() -> TuiState {
    base()
}

fn transcript() -> TuiState {
    let mut state = chat_state();
    state.messages.push(Message::new(
        Role::User,
        "Add an asciinema v2 export to `tipple sessions export`, and document the flag.",
    ));
    let mut reply = Message::new(Role::Assistant, "");
    reply.parts = vec![
        Part::Reasoning(
            "The exporter already walks the transcript; the cast writer needs a header line and one event per message."
                .to_string(),
        ),
        Part::Text(
            "Added the cast writer and wired it into the export command.\n\n- `SessionStore::export_cast` emits the v2 header and one event per message\n- `tipple sessions export <id> --format cast` writes `<id>.cast`\n- docs/commands.md documents the new format\n\n```rust\nlet cast = store.export_cast(&id)?;\nstd::fs::write(&path, cast)?;\n```\n\nNext: run `cargo test -p tipple-session`.".to_string(),
        ),
        Part::Tool(ToolCall {
            name: "edit_file".to_string(),
            summary: "part/session/src/export_cast.rs".to_string(),
            status: ToolStatus::Done,
            output: "wrote 41 lines".to_string(),
            expanded: false,
            started_ms: 0,
            checkpoint_id: None,
        }),
    ];
    state.messages.push(reply);
    state.reasoning_expanded = true;
    state
}

fn composer() -> TuiState {
    let mut state = chat_state();
    state.messages.push(Message::new(
        Role::User,
        "Which format does sessions export default to?",
    ));
    state.messages.push(Message::new(
        Role::Assistant,
        "JSON. Pass `--format cast` for the asciinema v2 recording.",
    ));
    state.input =
        "Keep the JSON default and add a --since flag,\nthen update the docs table.".to_string();
    state.cursor = state.input.chars().count();
    state
}

fn commands() -> TuiState {
    let mut state = chat_state();
    state
        .messages
        .push(Message::new(Role::User, "Show me the session commands."));
    state.messages.push(Message::new(
        Role::Assistant,
        "Start typing a command in the prompt to filter the list.",
    ));
    state.input = "/se".to_string();
    state.cursor = 3;
    state.palette_selected = 1;
    state
}

fn sidebar() -> TuiState {
    let mut state = chat_state();
    state
        .messages
        .push(Message::new(Role::User, "What changed in the workspace?"));
    state.messages.push(Message::new(
        Role::Assistant,
        "Two files are touched: the cast exporter and its test.",
    ));
    state.sidebar_open = true;
    state.tab = SideTab::Files;
    state.files = vec![
        FileEntry {
            path: "part/session/src/export_cast.rs".to_string(),
            status: Some('A'),
        },
        FileEntry {
            path: "part/session/src/lib.rs".to_string(),
            status: Some('M'),
        },
        FileEntry {
            path: "part/cli/src/lib.rs".to_string(),
            status: Some('M'),
        },
        FileEntry {
            path: "docs/commands.md".to_string(),
            status: Some('M'),
        },
        FileEntry {
            path: "README.md".to_string(),
            status: None,
        },
    ];
    state.diff = vec![
        DiffLine {
            kind: ' ',
            text: "pub mod export_cast;".to_string(),
        },
        DiffLine {
            kind: '+',
            text: "pub fn export_cast(&self, id: &str) -> Result<String> {".to_string(),
        },
    ];
    state.todos = vec![
        TodoItem {
            text: "Cast writer".to_string(),
            done: true,
        },
        TodoItem {
            text: "Docs table".to_string(),
            done: false,
        },
    ];
    state
}

fn settings() -> TuiState {
    let mut state = chat_state();
    state
        .messages
        .push(Message::new(Role::User, "Open the settings overlay."));
    state.settings_open = true;
    state.settings_selected = 0;
    state.mouse_enabled = true;
    state.wrap = true;
    state.notify = true;
    state.permission_mode = "ask".to_string();
    state.hooks_count = 2;
    state.skills = vec![
        ("deploy".to_string(), "Ship the release".to_string()),
        ("triage".to_string(), "Sort failing checks".to_string()),
    ];
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_text_emits_wide_glyphs_once() {
        let mut buffer = Buffer::new(4, 1);
        assert!(buffer.set(0, 0, Cell::new('東')));
        assert_eq!(ansi_text(&buffer), "\u{1b}[0m東 \u{1b}[0m\n");
    }

    #[test]
    fn ansi_text_keeps_combining_marks_with_their_base_cell() {
        let mut buffer = Buffer::new(4, 1);
        let mut cell = Cell::new('e');
        assert!(cell.push_combining('\u{301}'));
        assert!(buffer.set(0, 0, cell));
        assert!(buffer.set(1, 0, Cell::new('x')));
        assert_eq!(ansi_text(&buffer), "\u{1b}[0me\u{301}x\u{1b}[0m\n");
    }
}
