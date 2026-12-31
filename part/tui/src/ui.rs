use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::Frame;

use crate::state::{Focus, Message, Role, TuiState};

pub const SIDEBAR_MIN_WIDTH: u16 = 100;
pub const SIDEBAR_WIDTH: u16 = 38;
pub const PROMPT_SYMBOL: &str = "▸ ";
pub const CURSOR_BLOCK: &str = "▊";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneRects {
    pub tab_bar: Rect,
    pub transcript: Rect,
    pub composer: Rect,
    pub status_bar: Rect,
    pub sidebar: Option<Rect>,
}

pub fn composer_height(state: &TuiState) -> u16 {
    let lines = state.input.split('\n').count().max(1) as u16;
    (lines + 2).clamp(3, 8)
}

pub fn layout(area: Rect, composer_height: u16, sidebar_open: bool) -> PaneRects {
    let composer_height = composer_height.clamp(3, 8).min(area.height.saturating_sub(5).max(3));
    let vertical = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(composer_height),
        Constraint::Length(1),
    ]);
    let [tab_bar, body, composer, status_bar] = vertical.areas(area);
    let sidebar_visible = sidebar_open && area.width >= SIDEBAR_MIN_WIDTH;
    let (transcript, sidebar) = if sidebar_visible {
        let horizontal =
            Layout::horizontal([Constraint::Min(30), Constraint::Length(SIDEBAR_WIDTH)]);
        let [left, right] = horizontal.areas(body);
        (left, Some(right))
    } else {
        (body, None)
    };
    PaneRects {
        tab_bar,
        transcript,
        composer,
        status_bar,
        sidebar,
    }
}

pub fn draw(frame: &mut Frame, state: &TuiState) {
    let area = frame.area();
    if area.width < 20 || area.height < 6 {
        let line = Line::from("TippleTree: terminal too small");
        frame.render_widget(Paragraph::new(line), area);
        return;
    }
    let rects = layout(area, composer_height(state), state.sidebar_open);
    draw_tab_bar(frame, state, rects.tab_bar);
    draw_transcript(frame, state, rects.transcript);
    draw_composer(frame, state, rects.composer);
    draw_status_bar(frame, state, rects.status_bar);
    if let Some(sidebar) = rects.sidebar {
        draw_sidebar(frame, sidebar);
    }
}

fn draw_tab_bar(frame: &mut Frame, state: &TuiState, area: Rect) {
    let brand = Span::styled(
        " ✻ TippleTree ",
        Style::default()
            .fg(Color::Rgb(140, 200, 255))
            .add_modifier(Modifier::BOLD),
    );
    let separator = Span::styled("│ ", Style::default().fg(Color::DarkGray));
    let session = Span::styled(
        format!("session: mock · {}", state.model),
        Style::default().fg(Color::Gray),
    );
    let hint = Span::styled(
        " [Ctrl+B] sidebar  [Ctrl+C] quit ",
        Style::default().fg(Color::DarkGray),
    );
    let left = Line::from(vec![brand, separator, session]);
    let right_width = hint.width() as u16;
    let right_width = right_width.min(area.width);
    let left_area = Rect::new(
        area.x,
        area.y,
        area.width.saturating_sub(right_width),
        area.height,
    );
    let right_area = Rect::new(
        area.x + area.width.saturating_sub(right_width),
        area.y,
        right_width,
        area.height,
    );
    frame.render_widget(Paragraph::new(left), left_area);
    frame.render_widget(Paragraph::new(Line::from(hint)), right_area);
}

fn transcript_lines(state: &TuiState, width: usize) -> Vec<Line<'static>> {
    let width = width.max(8);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let last_index = state.messages.len().saturating_sub(1);
    for (index, message) in state.messages.iter().enumerate() {
        lines.extend(message_lines(
            message,
            width,
            state.cursor_visible(),
            index == last_index && state.is_streaming(),
        ));
    }
    lines
}

fn role_style(role: Role) -> Style {
    match role {
        Role::User => Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
        Role::Assistant => Style::default()
            .fg(Color::Rgb(140, 200, 255))
            .add_modifier(Modifier::BOLD),
        Role::Tool => Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
        Role::System => Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::ITALIC),
    }
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::User => "you ▸ ",
        Role::Assistant => "tipple ▸ ",
        Role::Tool => "tool ▸ ",
        Role::System => "system ▸ ",
    }
}

fn message_lines(
    message: &Message,
    width: usize,
    cursor_visible: bool,
    is_live_tail: bool,
) -> Vec<Line<'static>> {
    let prefix = role_label(message.role);
    let prefix_width = prefix.chars().count();
    let body_width = width.saturating_sub(prefix_width).max(8);
    let mut out = Vec::new();
    let text = message.text.as_str();
    let wrapped = wrap_text(text, body_width);
    if wrapped.is_empty() {
        let mut spans = vec![Span::styled(prefix.to_string(), role_style(message.role))];
        if message.streaming && cursor_visible {
            spans.push(Span::styled(
                CURSOR_BLOCK.to_string(),
                Style::default()
                    .fg(Color::Rgb(140, 200, 255))
                    .add_modifier(Modifier::BOLD),
            ));
        }
        out.push(Line::from(spans));
        return out;
    }
    for (index, line_text) in wrapped.into_iter().enumerate() {
        if index == 0 {
            let mut spans = vec![Span::styled(prefix.to_string(), role_style(message.role))];
            spans.push(Span::raw(line_text));
            if is_live_tail && cursor_visible {
                spans.push(Span::styled(
                    CURSOR_BLOCK.to_string(),
                    Style::default()
                        .fg(Color::Rgb(140, 200, 255))
                        .add_modifier(Modifier::BOLD),
                ));
            }
            out.push(Line::from(spans));
        } else {
            let pad = " ".repeat(prefix_width);
            out.push(Line::from(format!("{pad}{line_text}")));
        }
    }
    if message.streaming && cursor_visible && !is_live_tail {
        out.push(Line::from(format!(
            "{}{}",
            " ".repeat(prefix_width),
            CURSOR_BLOCK
        )));
    }
    out
}

fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(4);
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_len = 0usize;
        for word in raw.split_inclusive(' ') {
            let trimmed = word.trim_end();
            let word_len = trimmed.chars().count();
            if current_len > 0 && current_len + word_len > width {
                lines.push(current.trim_end().to_string());
                current.clear();
                current_len = 0;
            }
            if word_len > width {
                for ch in trimmed.chars() {
                    if current_len == width {
                        lines.push(current.clone());
                        current.clear();
                        current_len = 0;
                    }
                    current.push(ch);
                    current_len += 1;
                }
            } else {
                current.push_str(word);
                current_len += word.chars().count();
            }
        }
        lines.push(current.trim_end().to_string());
    }
    lines
}

fn splash_lines(state: &TuiState, width: u16) -> Vec<Line<'static>> {
    let title = "T I P P L E T R E E";
    let phase = state.shimmer_phase();
    let sweep = (phase * (title.len() as f32 + 8.0)) - 4.0;
    let mut spans: Vec<Span<'static>> = vec![Span::raw("   ✻  ")];
    for (index, ch) in title.chars().enumerate() {
        let distance = (index as f32 - sweep).abs();
        let intensity = if distance <= 5.0 {
            1.0 - distance / 5.0
        } else {
            0.0
        };
        let base = (90.0, 140.0, 200.0);
        let peak = (255.0, 240.0, 200.0);
        let r = base.0 + (peak.0 - base.0) * intensity;
        let g = base.1 + (peak.1 - base.1) * intensity;
        let b = base.2 + (peak.2 - base.2) * intensity;
        let style = Style::default()
            .fg(Color::Rgb(r as u8, g as u8, b as u8))
            .add_modifier(Modifier::BOLD);
        spans.push(Span::styled(ch.to_string(), style));
    }
    let subtitle = format!(
        "   {}  TippleTree · protocol v{} · mock feed streaming",
        state.spinner_frame(),
        tipple_core::protocol::PROTOCOL_VERSION
    );
    let tagline = "   Type a prompt and press Enter. Esc or q quits.";
    let _ = width;
    vec![
        Line::from(spans),
        Line::from(Span::styled(
            subtitle,
            Style::default().fg(Color::Gray),
        )),
        Line::from(Span::styled(
            tagline,
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(""),
    ]
}

fn draw_transcript(frame: &mut Frame, state: &TuiState, area: Rect) {
    let block = Block::bordered()
        .border_style(Style::default().fg(if state.focus == Focus::Transcript {
            Color::Rgb(140, 200, 255)
        } else {
            Color::DarkGray
        }))
        .title(Span::styled(
            " Transcript ",
            Style::default().fg(Color::Gray),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    if state.is_splash() {
        lines.extend(splash_lines(state, inner.width));
    }
    let body = transcript_lines(state, inner.width as usize);
    let total = lines.len() + body.len();
    let viewport = inner.height as usize;
    let max_scroll = total.saturating_sub(viewport);
    let scroll = state.scroll_from_bottom.min(max_scroll);
    let start = max_scroll.saturating_sub(scroll);
    let end = (start + viewport).min(total);
    lines.extend(body);
    if start < lines.len() && end > 0 {
        let visible: Vec<Line<'static>> = lines[start.min(lines.len())..end.min(lines.len())].to_vec();
        frame.render_widget(Paragraph::new(visible), inner);
    }
    if !state.follow_tail_active() {
        let hint = format!(" ↓ new output · G to follow ({}) ", scroll);
        if inner.height >= 1 {
            let y = inner.y + inner.height - 1;
            let width = (hint.chars().count() as u16).min(inner.width);
            let hint_area = Rect::new(inner.x + inner.width.saturating_sub(width), y, width, 1);
            frame.render_widget(
                Paragraph::new(Span::styled(
                    hint,
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Rgb(140, 200, 255)),
                )),
                hint_area,
            );
        }
    }
}

fn draw_composer(frame: &mut Frame, state: &TuiState, area: Rect) {
    let block = Block::bordered()
        .border_style(Style::default().fg(if state.focus == Focus::Composer {
            Color::Rgb(140, 200, 255)
        } else {
            Color::DarkGray
        }))
        .title(Span::styled(" Prompt ", Style::default().fg(Color::Gray)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    let prompt_style = Style::default().fg(Color::Gray);
    let mut spans: Vec<Span<'static>> = vec![Span::styled(PROMPT_SYMBOL, prompt_style)];
    if state.input.is_empty() {
        spans.push(Span::styled(
            "ask TippleTree…  / commands  @ files",
            Style::default().fg(Color::DarkGray),
        ));
    } else {
        spans.push(Span::raw(state.input.clone()));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), inner);
    if state.focus == Focus::Composer && state.cursor_visible() {
        let cursor = if state.input.is_empty() {
            0
        } else {
            state.input.chars().count()
        };
        let x = inner.x + (PROMPT_SYMBOL.chars().count() as u16) + cursor as u16;
        let x = x.min(inner.x + inner.width.saturating_sub(1));
        frame.set_cursor_position((x, inner.y));
    }
}

fn draw_status_bar(frame: &mut Frame, state: &TuiState, area: Rect) {
    let bg = Style::default().bg(Color::Rgb(28, 32, 42)).fg(Color::Gray);
    frame.render_widget(Block::default().style(bg), area);
    let (state_span, state_text) = if state.is_streaming() {
        (
            format!(" {} streaming", state.spinner_frame()),
            Color::Rgb(140, 200, 255),
        )
    } else {
        (" ○ idle".to_string(), Color::Gray)
    };
    let cost = state.cost_micros as f64 / 1_000_000.0;
    let right = format!(
        " {} tok  ${:.4}  [Tab] focus  [Ctrl+C] quit ",
        state.tokens, cost
    );
    let left = Line::from(vec![
        Span::styled(state_span, Style::default().fg(state_text).add_modifier(Modifier::BOLD)),
        Span::styled(
            format!("  model: {}  ", state.model),
            Style::default().fg(Color::Gray),
        ),
    ]);
    let right_line = Line::from(Span::styled(
        right.clone(),
        Style::default().fg(Color::DarkGray),
    ));
    let right_width = (right.chars().count() as u16).min(area.width);
    let left_area = Rect::new(
        area.x,
        area.y,
        area.width.saturating_sub(right_width),
        area.height,
    );
    let right_area = Rect::new(
        area.x + area.width.saturating_sub(right_width),
        area.y,
        right_width,
        area.height,
    );
    frame.render_widget(Paragraph::new(left), left_area);
    frame.render_widget(Paragraph::new(right_line), right_area);
}

fn draw_sidebar(frame: &mut Frame, area: Rect) {
    let block = Block::bordered()
        .border_style(Style::default().fg(Color::DarkGray))
        .title(Span::styled(" Files │ Diff │ Todo ", Style::default().fg(Color::Gray)));
    let text = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Side panel placeholder",
            Style::default().fg(Color::Gray).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "  Files, diff and todo views land",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "  once the core protocol is wired.",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "  Ctrl+B toggles this panel",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    frame.render_widget(Paragraph::new(text).block(block), area);
}

pub fn buffer_text(buf: &Buffer) -> String {
    let mut out = String::new();
    let width = buf.area.width as usize;
    for (index, cell) in buf.content.iter().enumerate() {
        if index % width == 0 && index > 0 {
            out.push('\n');
        }
        out.push_str(cell.symbol());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AppEvent, Event, Message, Role, TuiState};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn render(state: &TuiState, width: u16, height: u16) -> (String, Terminal<TestBackend>) {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, state)).unwrap();
        let text = buffer_text(terminal.backend().buffer());
        (text, terminal)
    }

    #[test]
    fn layout_shows_required_panes_at_full_size() {
        let area = Rect::new(0, 0, 120, 40);
        let rects = layout(area, 3, false);
        assert!(rects.transcript.height > 20);
        assert_eq!(rects.tab_bar.height, 1);
        assert_eq!(rects.status_bar.height, 1);
        assert_eq!(rects.composer.height, 3);
        assert!(rects.sidebar.is_none());
    }

    #[test]
    fn layout_hides_sidebar_below_threshold() {
        let area = Rect::new(0, 0, 90, 30);
        let rects = layout(area, 3, true);
        assert!(rects.sidebar.is_none());
        let wide = layout(Rect::new(0, 0, 110, 30), 3, true);
        assert!(wide.sidebar.is_some());
        assert_eq!(wide.sidebar.unwrap().width, SIDEBAR_WIDTH);
    }

    #[test]
    fn composer_height_grows_with_input() {
        let mut state = TuiState::new();
        assert_eq!(composer_height(&state), 3);
        state.input = "a\nb\nc\nd".to_string();
        assert_eq!(composer_height(&state), 6);
        state.input = "x\n".repeat(20);
        assert_eq!(composer_height(&state), 8);
    }

    #[test]
    fn renders_splash_header_composer_and_status() {
        let mut state = TuiState::new();
        state.apply(Event::Tick(500));
        let (text, _) = render(&state, 100, 30);
        assert!(text.contains("T I P P L E T R E E"));
        assert!(text.contains("TippleTree"));
        assert!(text.contains("Prompt"));
        assert!(text.contains("Transcript"));
        assert!(text.contains("idle"), "{text}");
        assert!(text.contains("claude-sonnet"));
    }

    #[test]
    fn renders_streaming_message_and_spinner() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::Delta(
            "streaming reply body".to_string(),
        )));
        state.apply(Event::Tick(240));
        let (text, _) = render(&state, 100, 30);
        assert!(text.contains("streaming reply body"));
        assert!(text.contains("streaming"));
        assert!(text.contains(SPINNER_FRAMES_LABEL));
    }

    const SPINNER_FRAMES_LABEL: &str = "⠸";

    #[test]
    fn transcript_is_virtualized_to_tail() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        for index in 0..80 {
            state
                .messages
                .push(Message::new(Role::Assistant, format!("line-{index:03} filler")));
        }
        let (text, _) = render(&state, 80, 16);
        assert!(text.contains("line-079"));
        assert!(!text.contains("line-000"));
    }

    #[test]
    fn scrolling_up_shows_older_lines_and_hint() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        for index in 0..80 {
            state
                .messages
                .push(Message::new(Role::Assistant, format!("line-{index:03} filler")));
        }
        state.scroll_up(60);
        let (text, _) = render(&state, 80, 16);
        assert!(!text.contains("line-079"));
        assert!(text.contains("to follow"));
    }

    #[test]
    fn sidebar_renders_when_toggled_on_wide_terminal() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        let (text, _) = render(&state, 120, 30);
        assert!(text.contains("Side panel placeholder"));
    }

    #[test]
    fn input_text_is_rendered_in_composer() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.input = "hello tipple".to_string();
        let (text, _) = render(&state, 100, 30);
        assert!(text.contains("hello tipple"));
    }

    #[test]
    fn tiny_terminal_degrades_gracefully() {
        let state = TuiState::new();
        let (text, _) = render(&state, 10, 4);
        assert!(text.contains("TippleTree"));
    }

    #[test]
    fn wrap_text_respects_width() {
        let lines = wrap_text("the quick brown fox jumps over the lazy dog", 12);
        assert!(lines.len() > 2);
        for line in lines {
            assert!(line.chars().count() <= 12);
        }
    }
}
