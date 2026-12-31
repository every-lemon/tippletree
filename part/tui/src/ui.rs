use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use ratatui::Frame;

use crate::state::{
    Focus, Message, Part, Role, ToolCall, ToolStatus, TuiState, COMMANDS,
};

pub const SIDEBAR_MIN_WIDTH: u16 = 100;
pub const SIDEBAR_WIDTH: u16 = 38;
pub const PROMPT_SYMBOL: &str = "▸ ";
pub const CURSOR_BLOCK: &str = "▊";
const ACCENT: Color = Color::Rgb(140, 200, 255);
const CODE_BG: Color = Color::Rgb(40, 44, 52);
const CODE_FG: Color = Color::Rgb(230, 190, 120);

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
    let composer_height = composer_height
        .clamp(3, 8)
        .min(area.height.saturating_sub(5).max(3));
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
    draw_overlays(frame, state, area, rects);
}

fn draw_tab_bar(frame: &mut Frame, state: &TuiState, area: Rect) {
    let brand = Span::styled(
        " ✻ TippleTree ",
        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
    );
    let separator = Span::styled("│ ", Style::default().fg(Color::DarkGray));
    let session_label = if state.session_id.is_empty() {
        "mock".to_string()
    } else {
        state.session_id.clone()
    };
    let session = Span::styled(
        format!("session: {session_label} · {}/{}", state.provider, state.model),
        Style::default().fg(Color::Gray),
    );
    let hint = Span::styled(
        " [Ctrl+B] sidebar  [Ctrl+C] quit ",
        Style::default().fg(Color::DarkGray),
    );
    let left = Line::from(vec![brand, separator, session]);
    let right_width = (hint.width() as u16).min(area.width);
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

fn role_style(role: Role) -> Style {
    match role {
        Role::User => Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        Role::Assistant => Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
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

fn transcript_lines(state: &TuiState, width: usize) -> Vec<Line<'static>> {
    let width = width.max(8);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let last_index = state.messages.len().saturating_sub(1);
    for (index, message) in state.messages.iter().enumerate() {
        lines.extend(message_lines(
            message,
            width,
            state,
            index == last_index,
        ));
    }
    lines
}

fn message_lines(
    message: &Message,
    width: usize,
    state: &TuiState,
    is_last: bool,
) -> Vec<Line<'static>> {
    let prefix = role_label(message.role);
    let prefix_style = role_style(message.role);
    let prefix_width = prefix.chars().count();
    let indent = " ".repeat(prefix_width);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut used_prefix = false;

    for part in &message.parts {
        match part {
            Part::Text(text) => {
                let render_width = if used_prefix {
                    width
                } else {
                    width.saturating_sub(prefix_width)
                };
                let rendered = markdown_lines(text, render_width.max(8));
                for rendered_line in rendered {
                    lines.push(attach_prefix(
                        rendered_line,
                        &mut used_prefix,
                        prefix,
                        prefix_style,
                        &indent,
                    ));
                }
            }
            Part::Reasoning(text) => {
                let expanded = state.reasoning_expanded;
                let marker = if expanded { "▾ " } else { "▸ " };
                let chars = text.chars().count();
                let label = if expanded {
                    format!("{marker}thinking")
                } else {
                    format!("{marker}thinking · {chars} chars · r to expand")
                };
                let header = Line::from(vec![Span::styled(
                    label,
                    Style::default()
                        .fg(Color::DarkGray)
                        .add_modifier(Modifier::ITALIC),
                )]);
                lines.push(attach_prefix(
                    header,
                    &mut used_prefix,
                    prefix,
                    prefix_style,
                    &indent,
                ));
                if expanded {
                    let body = wrap_text(text, width.saturating_sub(4).max(8));
                    for text_line in body {
                        let line = Line::from(vec![
                            Span::raw(indent.clone()),
                            Span::styled(
                                "  │ ",
                                Style::default().fg(Color::DarkGray),
                            ),
                            Span::styled(
                                text_line,
                                Style::default()
                                    .fg(Color::Gray)
                                    .add_modifier(Modifier::ITALIC),
                            ),
                        ]);
                        lines.push(line);
                    }
                }
            }
            Part::Tool(call) => {
                lines.extend(tool_lines(
                    call,
                    width,
                    state,
                    &mut used_prefix,
                    prefix,
                    prefix_style,
                    &indent,
                ));
            }
        }
    }

    if !used_prefix {
        lines.push(Line::from(Span::styled(prefix.to_string(), prefix_style)));
    }

    if message.streaming && is_last && state.cursor_visible() {
        append_cursor(&mut lines);
    }
    lines
}

fn attach_prefix(
    line: Line<'static>,
    used_prefix: &mut bool,
    prefix: &str,
    prefix_style: Style,
    indent: &str,
) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    if !*used_prefix {
        spans.push(Span::styled(prefix.to_string(), prefix_style));
        *used_prefix = true;
    } else {
        spans.push(Span::raw(indent.to_string()));
    }
    spans.extend(line.spans);
    Line::from(spans)
}

fn append_cursor(lines: &mut Vec<Line<'static>>) {
    let cursor = Span::styled(
        CURSOR_BLOCK.to_string(),
        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
    );
    if let Some(last) = lines.last_mut() {
        last.spans.push(cursor);
    } else {
        lines.push(Line::from(cursor));
    }
}

fn status_icon(status: ToolStatus, state: &TuiState) -> (&'static str, Style) {
    match status {
        ToolStatus::Pending => ("○", Style::default().fg(Color::DarkGray)),
        ToolStatus::Running => (
            state.spinner_frame(),
            Style::default().fg(Color::Yellow),
        ),
        ToolStatus::Done => ("✓", Style::default().fg(Color::Green)),
        ToolStatus::Failed => ("✗", Style::default().fg(Color::Red)),
    }
}

fn status_word(status: ToolStatus) -> &'static str {
    match status {
        ToolStatus::Pending => "pending",
        ToolStatus::Running => "running",
        ToolStatus::Done => "done",
        ToolStatus::Failed => "failed",
    }
}

fn tool_lines(
    call: &ToolCall,
    width: usize,
    state: &TuiState,
    used_prefix: &mut bool,
    prefix: &str,
    prefix_style: Style,
    indent: &str,
) -> Vec<Line<'static>> {
    let (icon, icon_style) = status_icon(call.status, state);
    let hint = if state.tools_expanded {
        "  (t collapses)"
    } else {
        "  (t expands)"
    };
    let mut spans = vec![
        Span::styled(format!("{icon} "), icon_style),
        Span::styled(
            call.name.clone(),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" {}", call.summary), Style::default().fg(Color::Gray)),
        Span::styled(
            format!(" · {}", status_word(call.status)),
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(hint, Style::default().fg(Color::DarkGray)),
    ];
    let mut header_spans = Vec::new();
    if !*used_prefix {
        header_spans.push(Span::styled(prefix.to_string(), prefix_style));
        *used_prefix = true;
    } else {
        header_spans.push(Span::raw(indent.to_string()));
    }
    header_spans.append(&mut spans);
    let mut out = vec![Line::from(header_spans)];

    if state.tools_expanded && !call.output.is_empty() {
        for raw in call.output.lines() {
            for wrapped in wrap_text(raw, width.saturating_sub(4).max(8)) {
                out.push(Line::from(vec![
                    Span::raw(indent.to_string()),
                    Span::styled("  │ ", Style::default().fg(Color::DarkGray)),
                    Span::styled(wrapped, Style::default().fg(Color::Gray)),
                ]));
            }
        }
    }
    out
}

pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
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

fn push_styled(
    spans: &mut Vec<Span<'static>>,
    buf: &mut String,
    in_code: bool,
    in_bold: bool,
) {
    if buf.is_empty() {
        return;
    }
    let mut style = Style::default();
    if in_code {
        style = style.fg(CODE_FG).bg(CODE_BG);
    }
    if in_bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    let text = std::mem::take(buf);
    spans.push(Span::styled(text, style));
}

fn inline_spans(text: &str) -> Vec<Span<'static>> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut buf = String::new();
    let mut in_code = false;
    let mut in_bold = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            push_styled(&mut spans, &mut buf, in_code, in_bold);
            in_code = !in_code;
            i += 1;
            continue;
        }
        if c == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            push_styled(&mut spans, &mut buf, in_code, in_bold);
            in_bold = !in_bold;
            i += 2;
            continue;
        }
        buf.push(c);
        i += 1;
    }
    push_styled(&mut spans, &mut buf, in_code, in_bold);
    if spans.is_empty() {
        spans.push(Span::raw(""));
    }
    spans
}

const KEYWORDS: [&str; 24] = [
    "fn", "let", "mut", "pub", "use", "impl", "struct", "enum", "match", "if", "else", "for",
    "while", "loop", "return", "async", "await", "move", "where", "const", "static", "trait",
    "true", "false",
];

fn highlight_code(line: &str) -> Vec<Span<'static>> {
    let chars: Vec<char> = line.chars().collect();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            let rest: String = chars[i..].iter().collect();
            spans.push(Span::styled(
                rest,
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::ITALIC),
            ));
            break;
        }
        if c == '"' || c == '\'' {
            let quote = c;
            let mut token = String::new();
            token.push(c);
            i += 1;
            while i < chars.len() {
                let ch = chars[i];
                token.push(ch);
                i += 1;
                if ch == quote {
                    break;
                }
            }
            spans.push(Span::styled(token, Style::default().fg(Color::Green)));
            continue;
        }
        if c.is_ascii_digit() {
            let mut token = String::new();
            while i < chars.len()
                && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == '_')
            {
                token.push(chars[i]);
                i += 1;
            }
            spans.push(Span::styled(token, Style::default().fg(Color::Yellow)));
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let mut token = String::new();
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                token.push(chars[i]);
                i += 1;
            }
            if KEYWORDS.contains(&token.as_str()) {
                spans.push(Span::styled(
                    token,
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                ));
            } else {
                spans.push(Span::raw(token));
            }
            continue;
        }
        spans.push(Span::raw(c.to_string()));
        i += 1;
    }
    if spans.is_empty() {
        spans.push(Span::raw(""));
    }
    spans
}

pub fn markdown_lines(text: &str, width: usize) -> Vec<Line<'static>> {
    let width = width.max(8);
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut in_code = false;
    for raw in text.split('\n') {
        let trimmed = raw.trim_end();
        if trimmed.trim_start().starts_with("```") {
            if in_code {
                in_code = false;
                out.push(Line::from(Span::styled(
                    "└────",
                    Style::default().fg(Color::DarkGray),
                )));
            } else {
                in_code = true;
                let lang = trimmed.trim().trim_start_matches('`');
                let label = if lang.is_empty() { "code" } else { lang };
                out.push(Line::from(Span::styled(
                    format!("┌─ {label}"),
                    Style::default().fg(Color::DarkGray),
                )));
            }
            continue;
        }
        if in_code {
            let mut spans = vec![Span::styled(
                "│ ",
                Style::default().fg(Color::DarkGray),
            )];
            spans.extend(highlight_code(trimmed));
            out.push(Line::from(spans));
            continue;
        }
        if trimmed.trim().is_empty() {
            out.push(Line::from(""));
            continue;
        }
        let indent_len = trimmed.len() - trimmed.trim_start().len();
        let body = &trimmed[indent_len..];
        if let Some(rest) = body.strip_prefix("### ") {
            out.push(Line::from(Span::styled(
                rest.to_string(),
                Style::default()
                    .fg(ACCENT)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )));
            continue;
        }
        if let Some(rest) = body.strip_prefix("## ") {
            out.push(Line::from(Span::styled(
                rest.to_string(),
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )));
            continue;
        }
        if let Some(rest) = body.strip_prefix("# ") {
            out.push(Line::from(Span::styled(
                rest.to_string(),
                Style::default()
                    .fg(ACCENT)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )));
            continue;
        }
        if let Some(rest) = body.strip_prefix("- ").or_else(|| body.strip_prefix("* ")) {
            for (index, wrapped) in wrap_text(rest, width.saturating_sub(2).max(8))
                .into_iter()
                .enumerate()
            {
                let lead = if index == 0 { "• " } else { "  " };
                let mut spans = vec![Span::raw(lead)];
                spans.extend(inline_spans(&wrapped));
                out.push(Line::from(spans));
            }
            continue;
        }
        if let Some(rest) = body.strip_prefix("> ") {
            for wrapped in wrap_text(rest, width.saturating_sub(2).max(8)) {
                out.push(Line::from(vec![
                    Span::styled("│ ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        wrapped,
                        Style::default()
                            .fg(Color::Gray)
                            .add_modifier(Modifier::ITALIC),
                    ),
                ]));
            }
            continue;
        }
        for wrapped in wrap_text(body, width) {
            out.push(Line::from(inline_spans(&wrapped)));
        }
    }
    out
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
    let tagline = "   Type a prompt and press Enter. / commands · Esc or q quits.";
    let _ = width;
    vec![
        Line::from(spans),
        Line::from(Span::styled(subtitle, Style::default().fg(Color::Gray))),
        Line::from(Span::styled(tagline, Style::default().fg(Color::DarkGray))),
        Line::from(""),
    ]
}

fn draw_transcript(frame: &mut Frame, state: &TuiState, area: Rect) {
    let block = Block::bordered()
        .border_style(Style::default().fg(if state.focus == Focus::Transcript {
            ACCENT
        } else {
            Color::DarkGray
        }))
        .title(Span::styled(" Transcript ", Style::default().fg(Color::Gray)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    if state.is_splash() {
        lines.extend(splash_lines(state, inner.width));
    }
    let body_start = lines.len();
    let body = transcript_lines(state, inner.width as usize);
    let total = body_start + body.len();
    let viewport = inner.height as usize;
    let max_scroll = total.saturating_sub(viewport);
    let scroll = state.scroll_from_bottom.min(max_scroll);
    let start = max_scroll.saturating_sub(scroll);
    let end = (start + viewport).min(total);
    lines.extend(body);
    if start < lines.len() && end > 0 {
        let visible: Vec<Line<'static>> =
            lines[start.min(lines.len())..end.min(lines.len())].to_vec();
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
                    Style::default().fg(Color::Black).bg(ACCENT),
                )),
                hint_area,
            );
        }
    }
}

fn draw_composer(frame: &mut Frame, state: &TuiState, area: Rect) {
    let block = Block::bordered()
        .border_style(Style::default().fg(if state.focus == Focus::Composer {
            ACCENT
        } else {
            Color::DarkGray
        }))
        .title(Span::styled(" Prompt ", Style::default().fg(Color::Gray)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let text_lines: Vec<&str> = state.input.split('\n').collect();
    let cursor_chars: Vec<char> = state.input.chars().collect();
    let cursor = state.cursor.min(cursor_chars.len());
    let mut line_index = 0usize;
    let mut col = 0usize;
    for (index, ch) in cursor_chars.iter().take(cursor).enumerate() {
        let _ = index;
        if *ch == '\n' {
            line_index += 1;
            col = 0;
        } else {
            col += 1;
        }
    }
    let visible_rows = inner.height as usize;
    let offset = if line_index >= visible_rows {
        line_index + 1 - visible_rows
    } else {
        0
    };
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (index, text_line) in text_lines.iter().enumerate().skip(offset).take(visible_rows) {
        let mut spans: Vec<Span<'static>> = Vec::new();
        if index == 0 {
            spans.push(Span::styled(PROMPT_SYMBOL, Style::default().fg(Color::Gray)));
        }
        if text_line.is_empty() && state.input.is_empty() {
            spans.push(Span::styled(
                "ask TippleTree…  / commands  @ files",
                Style::default().fg(Color::DarkGray),
            ));
        } else {
            spans.push(Span::raw((*text_line).to_string()));
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), inner);
    if state.focus == Focus::Composer && state.cursor_visible() {
        let prefix_width = if line_index == 0 {
            PROMPT_SYMBOL.chars().count()
        } else {
            0
        };
        let x = inner.x + (prefix_width + col) as u16;
        let y = inner.y + (line_index - offset) as u16;
        let x = x.min(inner.x + inner.width.saturating_sub(1));
        frame.set_cursor_position((x, y));
    }
}

fn draw_status_bar(frame: &mut Frame, state: &TuiState, area: Rect) {
    let bg = Style::default().bg(Color::Rgb(28, 32, 42)).fg(Color::Gray);
    frame.render_widget(Block::default().style(bg), area);
    let (state_span, state_color) = if state.is_streaming() {
        (format!(" {} streaming", state.spinner_frame()), ACCENT)
    } else {
        (" ○ idle".to_string(), Color::Gray)
    };
    let cost = state.cost_micros as f64 / 1_000_000.0;
    let right = format!(
        " {} tok  ${:.4}  [Tab] focus  [Ctrl+C] quit ",
        state.tokens, cost
    );
    let left = Line::from(vec![
        Span::styled(
            state_span,
            Style::default()
                .fg(state_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {}/{}  ", state.provider, state.model),
            Style::default().fg(Color::Gray),
        ),
        Span::styled(
            format!(
                "session {}  ",
                if state.session_id.is_empty() {
                    "new"
                } else {
                    state.session_id.as_str()
                }
            ),
            Style::default().fg(Color::DarkGray),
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
        .title(Span::styled(
            " Files │ Diff │ Todo ",
            Style::default().fg(Color::Gray),
        ));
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

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width).max(1);
    let height = height.min(area.height).max(1);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    Rect::new(x, y, width, height)
}

fn draw_approval_overlay(frame: &mut Frame, state: &TuiState, area: Rect) {
    let Some(prompt) = &state.approval else {
        return;
    };
    let width = area.width.saturating_sub(6).min(66);
    let height = 9.min(area.height);
    let overlay = centered_rect(area, width, height);
    frame.render_widget(Clear, overlay);
    let block = Block::bordered()
        .border_style(Style::default().fg(Color::Yellow))
        .title(Span::styled(
            " Permission required ",
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ));
    let wrapped_input = wrap_text(&prompt.input, width.saturating_sub(4).max(8) as usize);
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("tool: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            prompt.tool.clone(),
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
        ),
    ]));
    for preview in wrapped_input.into_iter().take(2) {
        lines.push(Line::from(Span::styled(
            format!("  {preview}"),
            Style::default().fg(Color::Gray),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("  y ", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
        Span::styled("allow once   ", Style::default().fg(Color::Gray)),
        Span::styled("a ", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
        Span::styled("always allow   ", Style::default().fg(Color::Gray)),
        Span::styled("n ", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
        Span::styled("deny", Style::default().fg(Color::Gray)),
    ]));
    frame.render_widget(Paragraph::new(lines).block(block), overlay);
}

fn draw_session_picker(frame: &mut Frame, state: &TuiState, area: Rect) {
    if state.session_picker.is_none() {
        return;
    }
    let rows = state.sessions.len() + 1;
    let height = (rows as u16 + 4).min(area.height);
    let width = area.width.saturating_sub(6).min(64);
    let overlay = centered_rect(area, width, height);
    frame.render_widget(Clear, overlay);
    let block = Block::bordered()
        .border_style(Style::default().fg(ACCENT))
        .title(Span::styled(
            " Sessions ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
    let selected = state.session_picker_index();
    let mut lines: Vec<Line<'static>> = Vec::new();
    let new_selected = selected == 0;
    lines.push(Line::from(Span::styled(
        format!(
            "{}＋ New session",
            if new_selected { "▸ " } else { "  " }
        ),
        if new_selected {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        },
    )));
    if state.sessions.is_empty() {
        lines.push(Line::from(Span::styled(
            "  no saved sessions yet",
            Style::default().fg(Color::DarkGray),
        )));
    }
    for (index, entry) in state.sessions.iter().enumerate() {
        let is_selected = selected == index + 1;
        let style = if is_selected {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        let marker = if is_selected { "▸ " } else { "  " };
        lines.push(Line::from(Span::styled(
            format!(
                "{marker}{} · {} · {} msgs",
                entry.id, entry.model, entry.messages
            ),
            style,
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " ↑↓ move · Enter open · Esc cancel",
        Style::default().fg(Color::DarkGray),
    )));
    frame.render_widget(Paragraph::new(lines).block(block), overlay);
}

fn draw_overlays(frame: &mut Frame, state: &TuiState, area: Rect, rects: PaneRects) {
    draw_approval_overlay(frame, state, area);
    draw_session_picker(frame, state, area);
    if state.palette_active() && state.model_picker.is_none() && !state.help_open {
        let matches = state.palette_matches();
        let height = (matches.len().max(1) as u16) + 2;
        let width = rects.composer.width.min(64);
        let y = rects.composer.y.saturating_sub(height);
        let palette_area = Rect::new(rects.composer.x, y.max(area.y), width, height);
        frame.render_widget(Clear, palette_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(ACCENT))
            .title(Span::styled(
                " Commands ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ));
        let mut lines: Vec<Line<'static>> = Vec::new();
        if matches.is_empty() {
            lines.push(Line::from(Span::styled(
                " no matching command",
                Style::default().fg(Color::DarkGray),
            )));
        }
        let selected = state.palette_index();
        for (index, (name, description)) in matches.iter().enumerate() {
            let is_selected = index == selected && !matches.is_empty();
            let style = if is_selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            let marker = if is_selected { "▸ " } else { "  " };
            lines.push(Line::from(Span::styled(
                format!("{marker}{name:<10} {description}"),
                style,
            )));
        }
        frame.render_widget(Paragraph::new(lines).block(block), palette_area);
    }

    if let Some(picker) = &state.model_picker {
        let models = state.filtered_models();
        let height = (models.len().max(1) as u16 + 5).min(area.height);
        let width = area.width.saturating_sub(4).min(58);
        let picker_area = centered_rect(area, width, height);
        frame.render_widget(Clear, picker_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(ACCENT))
            .title(Span::styled(
                " Model switcher ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ));
        let mut lines: Vec<Line<'static>> = Vec::new();
        lines.push(Line::from(vec![
            Span::styled("filter: ", Style::default().fg(Color::DarkGray)),
            Span::raw(picker.filter.clone()),
            Span::styled(CURSOR_BLOCK.to_string(), Style::default().fg(ACCENT)),
        ]));
        lines.push(Line::from(""));
        let selected = state.picker_index();
        for (index, model) in models.iter().enumerate() {
            let is_current = model.provider == state.provider && model.id == state.model;
            let is_selected = index == selected && !models.is_empty();
            let style = if is_selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else if is_current {
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            let marker = if is_selected { "▸ " } else { "  " };
            let current = if is_current { "  ✓" } else { "" };
            lines.push(Line::from(Span::styled(
                format!("{marker}{:<9} {}{current}", model.provider, model.id),
                style,
            )));
        }
        if models.is_empty() {
            lines.push(Line::from(Span::styled(
                "  no models match the filter",
                Style::default().fg(Color::DarkGray),
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            " ↑↓ move · Enter select · Esc cancel",
            Style::default().fg(Color::DarkGray),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), picker_area);
    }

    if state.help_open {
        let help_area = centered_rect(area, 62, 18);
        frame.render_widget(Clear, help_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(ACCENT))
            .title(Span::styled(
                " Help ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ));
        let entries = [
            ("Enter", "send prompt (or pick command)"),
            ("Shift+Enter", "insert newline"),
            ("Up / Down", "history (single line) or move cursor"),
            ("Left / Right", "move cursor"),
            ("Ctrl+W", "delete previous word"),
            ("Ctrl+A / Ctrl+E", "line start / end"),
            ("Ctrl+U / Ctrl+K", "kill line / kill to end"),
            ("/", "open command palette"),
            ("Tab", "complete command / toggle focus"),
            ("y / a / n", "approve once / always / deny tool"),
            ("j k / PgUp PgDn", "scroll transcript"),
            ("g / G", "top / follow tail"),
            ("r / t", "toggle reasoning / tool output"),
            ("Ctrl+B", "toggle side panel"),
            ("Esc", "clear, interrupt, then quit"),
            ("Ctrl+C", "cancel turn, press twice to quit"),
        ];
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (key, description) in entries {
            lines.push(Line::from(vec![
                Span::styled(format!("  {key:<16}"), Style::default().fg(ACCENT)),
                Span::styled(description.to_string(), Style::default().fg(Color::Gray)),
            ]));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!(
                "  Commands: {}",
                COMMANDS
                    .iter()
                    .map(|(name, _)| *name)
                    .collect::<Vec<_>>()
                    .join("  ")
            ),
            Style::default().fg(Color::DarkGray),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), help_area);
    }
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
    use crate::state::{AppEvent, Event, TuiState};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn render(state: &TuiState, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, state)).unwrap();
        buffer_text(terminal.backend().buffer())
    }

    fn pressed(code: crossterm::event::KeyCode) -> Event {
        Event::Key(crossterm::event::KeyEvent::new(
            code,
            crossterm::event::KeyModifiers::NONE,
        ))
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
        let text = render(&state, 100, 30);
        assert!(text.contains("T I P P L E T R E E"));
        assert!(text.contains("TippleTree"));
        assert!(text.contains("Prompt"));
        assert!(text.contains("Transcript"));
        assert!(text.contains("idle"));
        assert!(text.contains("anthropic/claude-sonnet"));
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
        let text = render(&state, 100, 30);
        assert!(text.contains("streaming reply body"));
        assert!(text.contains("streaming"));
        assert!(text.contains("⠸"));
    }

    #[test]
    fn renders_tool_cards_with_statuses() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "read_file".to_string(),
            summary: "src/lib.rs".to_string(),
        }));
        let text = render(&state, 100, 30);
        assert!(text.contains("read_file"));
        assert!(text.contains("running"));
        assert!(text.contains("src/lib.rs"));
        state.apply(Event::App(AppEvent::ToolCallProgress(
            "fn main() {}".to_string(),
        )));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
        state.tools_expanded = true;
        let text = render(&state, 100, 30);
        assert!(text.contains("done"));
        assert!(text.contains("fn main() {}"));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "cargo test".to_string(),
            summary: "".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: false }));
        let text = render(&state, 100, 30);
        assert!(text.contains("failed"));
    }

    #[test]
    fn reasoning_block_is_collapsed_until_expanded() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ReasoningDelta(
            "secret chain of thought".to_string(),
        )));
        let text = render(&state, 100, 30);
        assert!(text.contains("thinking"));
        assert!(text.contains("r to expand"));
        assert!(!text.contains("secret chain of thought"));
        state.reasoning_expanded = true;
        let text = render(&state, 100, 30);
        assert!(text.contains("secret chain of thought"));
    }

    #[test]
    fn markdown_headings_bullets_and_code_are_rendered() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.messages.push(Message::new(
            Role::Assistant,
            "# Title\n- item one\nUse `inline` here\n```rust\nlet x = 1;\n```",
        ));
        let text = render(&state, 100, 30);
        assert!(text.contains("Title"));
        assert!(text.contains("• item one"));
        assert!(text.contains("inline"));
        assert!(text.contains("┌─ rust"));
        assert!(text.contains("let x = 1;"));
    }

    #[test]
    fn transcript_is_virtualized_to_tail() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        for index in 0..80 {
            state.messages.push(Message::new(
                Role::Assistant,
                format!("line-{index:03} filler"),
            ));
        }
        let text = render(&state, 80, 16);
        assert!(text.contains("line-079"));
        assert!(!text.contains("line-000"));
    }

    #[test]
    fn scrolling_up_shows_older_lines_and_hint() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        for index in 0..80 {
            state.messages.push(Message::new(
                Role::Assistant,
                format!("line-{index:03} filler"),
            ));
        }
        state.scroll_up(60);
        let text = render(&state, 80, 16);
        assert!(!text.contains("line-079"));
        assert!(text.contains("to follow"));
    }

    #[test]
    fn sidebar_renders_when_toggled_on_wide_terminal() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        let text = render(&state, 120, 30);
        assert!(text.contains("Side panel placeholder"));
    }

    #[test]
    fn input_text_is_rendered_in_composer() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.input = "hello tipple".to_string();
        let text = render(&state, 100, 30);
        assert!(text.contains("hello tipple"));
    }

    #[test]
    fn slash_palette_renders_filtered_entries() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(pressed(crossterm::event::KeyCode::Char('/')));
        let text = render(&state, 100, 30);
        assert!(text.contains("/model"));
        assert!(text.contains("/clear"));
        assert!(text.contains("/help"));
        assert!(text.contains("/quit"));
        for ch in "mo".chars() {
            state.apply(pressed(crossterm::event::KeyCode::Char(ch)));
        }
        let text = render(&state, 100, 30);
        assert!(text.contains("/model"));
        assert!(!text.contains("/clear"));
    }

    #[test]
    fn model_picker_overlay_renders_models() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.model_picker = Some(crate::state::ModelPicker {
            filter: String::new(),
            selected: 0,
        });
        let text = render(&state, 100, 30);
        assert!(text.contains("Model switcher"));
        assert!(text.contains("claude-sonnet"));
        assert!(text.contains("gpt-5-codex"));
    }

    #[test]
    fn help_overlay_renders_bindings() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.help_open = true;
        let text = render(&state, 100, 30);
        assert!(text.contains("Help"));
        assert!(text.contains("Shift+Enter"));
    }

    #[test]
    fn tiny_terminal_degrades_gracefully() {
        let state = TuiState::new();
        let text = render(&state, 10, 4);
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

    #[test]
    fn code_highlighting_styles_keywords_strings_and_comments() {
        let spans = highlight_code("let x = \"hi\"; // note");
        let rendered: String = spans.iter().map(|span| span.content.to_string()).collect();
        assert_eq!(rendered, "let x = \"hi\"; // note");
        assert!(spans.len() > 1);
    }
}
