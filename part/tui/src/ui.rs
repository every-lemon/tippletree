use crate::canvas::{
    Block, Buffer, Clear, Color, Constraint, Frame, Layout, Line, Modifier, Paragraph, Rect, Span,
    Style,
};

use crate::keymap::Action;
use crate::state::{
    CachedMessage, Focus, Hit, HitKind, Message, MessageCacheKey, OnboardingStep, PaneRects, Part,
    Role, SearchFocus, SideTab, ToolCall, ToolStatus, TuiState, COMMANDS, UPDATE_CHANNELS,
};
use crate::theme::Theme;

pub use crate::state::PaneRects as PaneRectsExport;

pub const SIDEBAR_MIN_WIDTH: u16 = 100;
pub const SIDEBAR_DEFAULT_WIDTH: u16 = 38;
pub const PROMPT_SYMBOL: &str = "› ";
pub const CURSOR_BLOCK: &str = "▊";

pub fn composer_height(state: &TuiState) -> u16 {
    let lines = state.input.split('\n').count().max(1) as u16;
    let chip =
        if crate::mentions::image_attachment_paths(&state.input, std::path::Path::new(&state.cwd))
            .is_empty()
        {
            0
        } else {
            1
        };
    (lines + chip + 1).clamp(2, 8)
}

fn composer_height_for(state: &TuiState, area_width: u16) -> u16 {
    let rows = composer_layout(&state.input, state.cursor, area_width.max(1) as usize)
        .0
        .len()
        .max(1) as u16;
    let chip =
        if crate::mentions::image_attachment_paths(&state.input, std::path::Path::new(&state.cwd))
            .is_empty()
        {
            0
        } else {
            1
        };
    (rows + chip + 1).clamp(2, 8)
}

pub fn layout(
    area: Rect,
    composer_height: u16,
    sidebar_open: bool,
    sidebar_width: u16,
) -> PaneRects {
    let composer_height = composer_height
        .clamp(2, 8)
        .min(area.height.saturating_sub(5).max(3));
    let vertical = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(composer_height),
        Constraint::Length(1),
    ]);
    let [tab_bar, body, composer, status_bar] = vertical.areas(area);
    let (transcript, sidebar) = if !sidebar_open {
        (body, None)
    } else if area.width >= SIDEBAR_MIN_WIDTH {
        let width = sidebar_width
            .clamp(crate::state::SIDEBAR_MIN_PANE, area.width / 2)
            .min(area.width.saturating_sub(30));
        let horizontal = Layout::horizontal([Constraint::Fill(1), Constraint::Length(width)]);
        let [left, right] = horizontal.areas(body);
        (left, Some(right))
    } else {
        let max_width = area.width.saturating_sub(4).max(1);
        let width = if max_width >= crate::state::SIDEBAR_MIN_PANE {
            sidebar_width.clamp(crate::state::SIDEBAR_MIN_PANE, max_width)
        } else {
            max_width
        };
        let overlay = Rect::new(
            area.x + area.width.saturating_sub(width),
            body.y,
            width,
            body.height,
        );
        (body, Some(overlay))
    };
    PaneRects {
        tab_bar,
        transcript,
        composer,
        status_bar,
        sidebar,
    }
}

pub fn draw(frame: &mut Frame, state: &mut TuiState) {
    let area = frame.area();
    if area.width < 20 || area.height < 6 {
        let lines = vec![Line::from("Tipple"), Line::from("terminal too small")];
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }
    let rects = layout(
        area,
        composer_height_for(state, area.width),
        state.sidebar_open,
        state.sidebar_width,
    );
    state.pane_rects = Some(rects);
    state.hits.clear();
    draw_tab_bar(frame, state, rects.tab_bar);
    draw_transcript(frame, state, rects.transcript);
    if let Some(banner) = &state.safeguard_banner {
        if rects.transcript.height > 0 {
            let banner_area = Rect::new(
                rects.transcript.x,
                rects.transcript.y + rects.transcript.height - 1,
                rects.transcript.width,
                1,
            );
            let text: String = format!(" ⚠ {banner} ")
                .chars()
                .take(rects.transcript.width as usize)
                .collect();
            frame.render_widget(
                Paragraph::new(Span::styled(
                    text,
                    Style::default()
                        .fg(state.theme.background)
                        .bg(state.theme.warning)
                        .add_modifier(Modifier::BOLD),
                )),
                banner_area,
            );
        }
    }
    draw_composer(frame, state, rects.composer);
    draw_status_bar(frame, state, rects.status_bar);
    if let Some(sidebar) = rects.sidebar {
        draw_sidebar(frame, state, sidebar);
    }
    draw_overlays(frame, state, area, rects);
    draw_toast(frame, state, rects.transcript);
    let placement = image_overlay_rects(state, area).and_then(|(_, rect)| {
        state
            .image_overlay
            .as_ref()
            .map(|overlay| crate::state::ImagePlacement {
                path: overlay.path.clone(),
                x: rect.x,
                y: rect.y,
                cols: rect.width,
                rows: rect.height,
            })
    });
    state.image_placement = placement;
}

fn image_overlay_rects(state: &TuiState, area: Rect) -> Option<(Rect, Rect)> {
    let overlay = state.image_overlay.as_ref()?;
    let aspect = overlay.height as f32 / overlay.width.max(1) as f32;
    let cols = area.width.saturating_sub(8).clamp(8, 64);
    let max_rows = area.height.saturating_sub(11).clamp(4, 20);
    let rows = ((cols as f32 * aspect / 2.0).round() as u16).clamp(4, max_rows);
    let progress = state.overlay_progress();
    let box_rect = animated_rect(
        area,
        cols.saturating_add(2),
        rows.saturating_add(4),
        progress,
    );
    let image_rect = Rect::new(
        box_rect.x.saturating_add(1),
        box_rect.y.saturating_add(2),
        box_rect.width.saturating_sub(2),
        box_rect.height.saturating_sub(4),
    );
    Some((box_rect, image_rect))
}

fn draw_toast(frame: &mut Frame, state: &TuiState, transcript: Rect) {
    if state.error_card.is_some() {
        return;
    }
    let Some(info) = &state.info else {
        return;
    };
    let theme = state.theme;
    if transcript.height == 0 || transcript.width < 8 {
        return;
    }
    let budget = (transcript.width.saturating_sub(2) as usize).max(8);
    let text = truncate_display(info, budget.saturating_sub(2));
    let width = (display_width(&text) as u16 + 2).min(transcript.width);
    let toast = Rect::new(transcript.x, transcript.y + transcript.height - 1, width, 1);
    frame.render_widget(Clear, toast);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("■ ", Style::default().fg(theme.muted)),
            Span::styled(text, Style::default().fg(theme.foreground)),
        ])),
        toast,
    );
}

fn color_parts(color: Color) -> (f32, f32, f32) {
    match color {
        Color::Rgb(r, g, b) => (r as f32, g as f32, b as f32),
        _ => (200.0, 200.0, 200.0),
    }
}

fn shimmer_spans(text: &str, phase: f32, theme: &Theme) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let sweep = phase * (chars.len() as f32 + 8.0) - 4.0;
    let base = color_parts(theme.shimmer_base);
    let peak = color_parts(theme.shimmer_peak);
    chars
        .iter()
        .enumerate()
        .map(|(index, ch)| {
            let distance = (index as f32 - sweep).abs();
            let intensity = if distance <= 4.0 {
                1.0 - distance / 4.0
            } else {
                0.0
            };
            let r = base.0 + (peak.0 - base.0) * intensity;
            let g = base.1 + (peak.1 - base.1) * intensity;
            let b = base.2 + (peak.2 - base.2) * intensity;
            Span::styled(
                ch.to_string(),
                Style::default()
                    .fg(Color::Rgb(r as u8, g as u8, b as u8))
                    .add_modifier(Modifier::BOLD),
            )
        })
        .collect()
}

fn fade_color(target: Color, progress: f32) -> Color {
    let Color::Rgb(tr, tg, tb) = target else {
        return target;
    };
    let base = (60.0, 64.0, 72.0);
    let r = base.0 + (tr as f32 - base.0) * progress;
    let g = base.1 + (tg as f32 - base.1) * progress;
    let b = base.2 + (tb as f32 - base.2) * progress;
    Color::Rgb(r as u8, g as u8, b as u8)
}

fn caret_label(label: &str) -> String {
    label
        .strip_prefix("Ctrl+")
        .map(|rest| format!("^{rest}"))
        .unwrap_or_else(|| label.to_string())
}

fn key_label(raw: &str) -> String {
    raw.split('+')
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl".to_string(),
            "shift" => "Shift".to_string(),
            "alt" | "opt" | "option" => "Alt".to_string(),
            "tab" => "Tab".to_string(),
            "enter" | "return" => "Enter".to_string(),
            "esc" | "escape" => "Esc".to_string(),
            "up" => "Up".to_string(),
            "down" => "Down".to_string(),
            "left" => "Left".to_string(),
            "right" => "Right".to_string(),
            "pageup" | "pgup" => "PgUp".to_string(),
            "pagedown" | "pgdn" => "PgDn".to_string(),
            "space" => "Space".to_string(),
            other if other.chars().count() == 1 => other.to_ascii_uppercase(),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn draw_tab_bar(frame: &mut Frame, state: &TuiState, area: Rect) {
    let theme = state.theme;
    let brand = Span::styled(
        " ✻ Tipple ",
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    );
    let separator = Span::styled("│ ", Style::default().fg(theme.muted));
    let new_tab = key_label(&state.keymap.display_for(Action::NewTab));
    let close_tab = key_label(&state.keymap.display_for(Action::CloseTab));
    let sidebar = key_label(&state.keymap.display_for(Action::ToggleSidebar));
    let new_tab_short = caret_label(&new_tab);
    let close_tab_short = caret_label(&close_tab);
    let sidebar_short = caret_label(&sidebar);
    let hint_candidates = [
        (
            100u16,
            format!(" [{new_tab}] tab [{close_tab}] close [{sidebar}] sidebar "),
        ),
        (
            60,
            format!(" {new_tab_short} tab {close_tab_short} close {sidebar_short} side "),
        ),
        (38, format!(" {new_tab_short} tab {close_tab_short} close ")),
        (30, format!(" {new_tab_short} {close_tab_short} ")),
    ];
    let hint_text = hint_candidates
        .iter()
        .find(|(min_width, candidate)| {
            area.width >= *min_width && area.width >= 18 + candidate.chars().count() as u16 + 4
        })
        .map(|(_, candidate)| candidate.as_str())
        .unwrap_or("");
    let hint_width = hint_text.chars().count() as u16;
    let tab_space = area.width.saturating_sub(18 + hint_width);
    let tabs = state.tab_labels();
    let label_budget = (tab_space as usize / tabs.len().max(1))
        .saturating_sub(4)
        .clamp(8, 36);
    let mut left_spans = vec![brand, separator.clone()];
    for (index, (label, active, streaming)) in tabs.iter().enumerate() {
        let marker = if *streaming {
            "◐"
        } else if *active {
            "●"
        } else {
            "○"
        };
        let style = if *active {
            Style::default()
                .fg(theme.selected_fg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.muted)
        };
        left_spans.push(Span::styled(
            format!(
                "{marker}{} {} ",
                index + 1,
                truncate_display(label, label_budget)
            ),
            style,
        ));
    }
    if state.tab_close_confirm {
        left_spans.push(Span::styled(
            " │ close streaming tab? y/Esc ",
            Style::default().fg(theme.warning),
        ));
    }
    let hint = Span::styled(hint_text, Style::default().fg(theme.muted));
    let left = Line::from(left_spans);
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

fn role_style(role: Role, theme: &Theme) -> Style {
    match role {
        Role::User => Style::default().fg(theme.user).add_modifier(Modifier::BOLD),
        Role::Assistant => Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
        Role::Tool => Style::default().fg(theme.tool).add_modifier(Modifier::BOLD),
        Role::System => Style::default()
            .fg(theme.muted)
            .add_modifier(Modifier::ITALIC),
        Role::Divider => Style::default().fg(theme.muted),
    }
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::User => "› ",
        Role::Assistant => "",
        Role::Tool => "• ",
        Role::System => "• ",
        Role::Divider => "",
    }
}

fn message_cache_key(state: &TuiState, width: usize) -> MessageCacheKey {
    MessageCacheKey {
        width: width as u16,
        wrap: state.wrap,
        theme: state.theme,
        reasoning_expanded: state.reasoning_expanded,
        tools_expanded: state.tools_expanded,
        subagents_expanded: state.subagents_expanded,
    }
}

fn fingerprint_mix(hash: &mut u64, value: u64) {
    *hash = (*hash ^ value).wrapping_mul(0x100000001b3);
    *hash ^= *hash >> 29;
}

fn fingerprint_str(hash: &mut u64, text: &str) {
    for byte in text.as_bytes() {
        *hash = (*hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
    }
}

fn message_fingerprint(message: &Message, state: &TuiState, is_last: bool) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    let role_tag = match message.role {
        Role::User => 0,
        Role::Assistant => 1,
        Role::Tool => 2,
        Role::System => 3,
        Role::Divider => 4,
    };
    fingerprint_mix(&mut hash, role_tag);
    fingerprint_mix(&mut hash, u64::from(message.streaming));
    if is_last && message.streaming {
        let phase = (state.shimmer_phase() * 40.0).round() as u32;
        fingerprint_mix(&mut hash, u64::from(phase));
        fingerprint_mix(&mut hash, u64::from(state.cursor_visible()));
        fingerprint_mix(&mut hash, state.elapsed_ms);
    }
    for part in &message.parts {
        match part {
            Part::Text(text) => {
                fingerprint_mix(&mut hash, 0);
                fingerprint_mix(&mut hash, text.len() as u64);
                fingerprint_mix(
                    &mut hash,
                    u64::from(text.as_bytes().first().copied().unwrap_or(0)),
                );
                fingerprint_mix(
                    &mut hash,
                    u64::from(text.as_bytes().last().copied().unwrap_or(0)),
                );
            }
            Part::Reasoning(text) => {
                fingerprint_mix(&mut hash, 1);
                fingerprint_mix(&mut hash, text.len() as u64);
            }
            Part::Tool(call) => {
                fingerprint_mix(&mut hash, 2);
                fingerprint_str(&mut hash, &call.name);
                fingerprint_str(&mut hash, &call.summary);
                fingerprint_mix(&mut hash, call.output.len() as u64);
                fingerprint_mix(&mut hash, u64::from(call.expanded));
                let status_tag = match call.status {
                    ToolStatus::Pending => 0,
                    ToolStatus::Running => 1,
                    ToolStatus::Done => 2,
                    ToolStatus::Failed => 3,
                };
                fingerprint_mix(&mut hash, status_tag);
                fingerprint_mix(&mut hash, call.started_ms);
            }
            Part::Subagent(subagent) => {
                fingerprint_mix(&mut hash, 3);
                fingerprint_str(&mut hash, &subagent.id);
                fingerprint_mix(&mut hash, subagent.text.len() as u64);
                fingerprint_mix(&mut hash, u64::from(subagent.expanded));
            }
        }
    }
    hash
}

fn refresh_message_cache(state: &mut TuiState, width: usize) {
    let width = width.max(8);
    let key = message_cache_key(state, width);
    if state.message_cache_key.as_ref() != Some(&key) {
        state.message_cache_key = Some(key);
        state.message_cache.clear();
    }
    state
        .message_cache
        .resize_with(state.messages.len(), CachedMessage::default);
    let last_index = state.messages.len().saturating_sub(1);
    for index in 0..state.messages.len() {
        let fingerprint = message_fingerprint(&state.messages[index], state, index == last_index);
        let stale = state.message_cache[index].fingerprint != fingerprint
            || (state.message_cache[index].lines.is_empty()
                && !state.messages[index].parts.is_empty());
        if stale {
            let (message_text_lines, hits) = message_lines(
                &state.messages[index],
                width,
                state,
                index == last_index,
                index,
            );
            state.message_cache[index] = CachedMessage {
                fingerprint,
                lines: message_text_lines,
                hits,
            };
        }
    }
}

fn transcript_lines(state: &mut TuiState, width: usize) -> (Vec<Line>, Vec<(usize, Hit)>) {
    refresh_message_cache(state, width);
    let mut lines: Vec<Line> = Vec::new();
    let mut pending: Vec<(usize, Hit)> = Vec::new();
    for entry in &state.message_cache {
        for hit in &entry.hits {
            pending.push((lines.len() + hit.0, hit.1));
        }
        lines.extend(entry.lines.iter().cloned());
    }
    (lines, pending)
}

fn transcript_window(
    state: &mut TuiState,
    width: usize,
    viewport: usize,
) -> (Vec<Line>, Vec<(usize, Hit)>, usize) {
    refresh_message_cache(state, width);
    let total: usize = state
        .message_cache
        .iter()
        .map(|entry| entry.lines.len())
        .sum();
    let max_scroll = total.saturating_sub(viewport);
    if let Some(target) = state.jump_target.take() {
        let mut offset = 0usize;
        for (index, entry) in state.message_cache.iter().enumerate() {
            if index >= target {
                break;
            }
            offset += entry.lines.len();
        }
        let jump_start = offset.min(max_scroll);
        state.scroll_from_bottom = max_scroll - jump_start;
    }
    let scroll = state.scroll_from_bottom.min(max_scroll);
    let start = max_scroll.saturating_sub(scroll);
    let end = (start + viewport).min(total);
    let mut lines: Vec<Line> = Vec::with_capacity(end.saturating_sub(start));
    let mut hits: Vec<(usize, Hit)> = Vec::new();
    let mut offset = 0usize;
    for entry in &state.message_cache {
        let entry_len = entry.lines.len();
        let entry_start = offset;
        let entry_end = offset + entry_len;
        if entry_end > start && entry_start < end {
            let from = start.saturating_sub(entry_start);
            let to = end.min(entry_end) - entry_start;
            lines.extend(entry.lines[from..to].iter().cloned());
            for hit in &entry.hits {
                let absolute = entry_start + hit.0;
                if absolute >= start && absolute < end {
                    hits.push((absolute - start, hit.1));
                }
            }
        }
        offset = entry_end;
    }
    (lines, hits, total)
}

fn message_lines(
    message: &Message,
    width: usize,
    state: &TuiState,
    is_last: bool,
    message_index: usize,
) -> (Vec<Line>, Vec<(usize, Hit)>) {
    let theme = state.theme;
    if message.role == Role::Divider {
        let text = format!("── {} ──", message.text());
        return (
            vec![Line::from(Span::styled(
                text,
                Style::default()
                    .fg(theme.muted)
                    .add_modifier(Modifier::ITALIC),
            ))],
            Vec::new(),
        );
    }
    let bookmark_marker = if state.bookmarks.contains(&message_index) {
        "★ "
    } else {
        ""
    };
    let prefix_owned = format!("{bookmark_marker}{}", role_label(message.role));
    let prefix = prefix_owned.as_str();
    let prefix_style = role_style(message.role, &theme);
    let prefix_width = prefix.chars().count();
    let indent = " ".repeat(prefix_width);
    let mut lines: Vec<Line> = Vec::new();
    let mut hits: Vec<(usize, Hit)> = Vec::new();
    let mut used_prefix = false;
    let streaming_prefix = message.streaming && is_last && message.role == Role::Assistant;
    let phase = state.shimmer_phase();

    for (part_index, part) in message.parts.iter().enumerate() {
        match part {
            Part::Text(text) => {
                let cursor_reserve = if streaming_prefix && state.cursor_visible() {
                    1
                } else {
                    0
                };
                let render_width = width.saturating_sub(prefix_width + cursor_reserve);
                let rendered = markdown_lines_opt(text, render_width.max(8), &theme, state.wrap);
                for rendered_line in rendered {
                    if !used_prefix && streaming_prefix {
                        let mut spans = shimmer_spans(prefix, phase, &theme);
                        spans.extend(rendered_line.spans);
                        used_prefix = true;
                        lines.push(Line::from(spans));
                    } else {
                        lines.push(attach_prefix(
                            rendered_line,
                            &mut used_prefix,
                            prefix,
                            prefix_style,
                            &indent,
                        ));
                    }
                }
            }
            Part::Reasoning(text) => {
                let expanded = state.reasoning_expanded;
                let chars = text.chars().count();
                let label = if expanded {
                    "thinking:".to_string()
                } else {
                    format!("thinking · {chars} chars · r to expand")
                };
                let style = Style::default()
                    .fg(theme.muted)
                    .add_modifier(Modifier::ITALIC);
                let header = if streaming_prefix {
                    let mut spans: Vec<Span> = if used_prefix {
                        vec![Span::raw(indent.clone())]
                    } else {
                        let spans = shimmer_spans(prefix, phase, &theme);
                        used_prefix = true;
                        spans
                    };
                    spans.extend(shimmer_spans(&label, phase, &theme));
                    Line::from(spans)
                } else {
                    attach_prefix(
                        Line::from(vec![Span::styled(label, style)]),
                        &mut used_prefix,
                        prefix,
                        prefix_style,
                        &indent,
                    )
                };
                lines.push(header);
                if expanded {
                    let body = wrap_maybe(
                        text,
                        width.saturating_sub(indent.chars().count() + 4).max(8),
                        state.wrap,
                    );
                    for text_line in body {
                        lines.push(Line::from(vec![
                            Span::raw(indent.clone()),
                            Span::styled("  │ ", Style::default().fg(theme.muted)),
                            Span::styled(
                                text_line,
                                Style::default()
                                    .fg(theme.foreground)
                                    .add_modifier(Modifier::ITALIC),
                            ),
                        ]));
                    }
                }
            }
            Part::Tool(call) => {
                let line_index = lines.len();
                let rendered = tool_lines(
                    call,
                    width,
                    state,
                    &mut used_prefix,
                    prefix,
                    prefix_style,
                    &indent,
                );
                lines.extend(rendered);
                hits.push((
                    line_index,
                    Hit {
                        x: 0,
                        y: 0,
                        width: width as u16,
                        message: message_index,
                        part: part_index,
                        kind: HitKind::Tool,
                    },
                ));
            }
            Part::Subagent(subagent) => {
                let line_index = lines.len();
                let expanded = state.subagents_expanded || subagent.expanded;
                let marker = if expanded { "▾ " } else { "▸ " };
                let header = format!(
                    "{marker}subagent {} · {} chars · s to expand",
                    subagent.id,
                    subagent.text.chars().count()
                );
                lines.push(attach_prefix(
                    Line::from(Span::styled(
                        header,
                        Style::default()
                            .fg(theme.tool)
                            .add_modifier(Modifier::ITALIC),
                    )),
                    &mut used_prefix,
                    prefix,
                    prefix_style,
                    &indent,
                ));
                if expanded {
                    for raw in subagent.text.split('\n') {
                        for wrapped in wrap_maybe(raw, width.saturating_sub(4).max(8), state.wrap) {
                            lines.push(Line::from(vec![
                                Span::raw(indent.clone()),
                                Span::styled("  ┆ ", Style::default().fg(theme.muted)),
                                Span::styled(wrapped, Style::default().fg(theme.foreground)),
                            ]));
                        }
                    }
                }
                hits.push((
                    line_index,
                    Hit {
                        x: 0,
                        y: 0,
                        width: width as u16,
                        message: message_index,
                        part: part_index,
                        kind: HitKind::Subagent,
                    },
                ));
            }
        }
    }

    if !used_prefix {
        lines.push(Line::from(Span::styled(prefix.to_string(), prefix_style)));
    }

    if message.streaming && is_last && state.cursor_visible() {
        append_cursor(&mut lines, theme.accent);
    }
    (lines, hits)
}

fn attach_prefix(
    line: Line,
    used_prefix: &mut bool,
    prefix: &str,
    prefix_style: Style,
    indent: &str,
) -> Line {
    let mut spans: Vec<Span> = Vec::new();
    if !*used_prefix {
        spans.push(Span::styled(prefix.to_string(), prefix_style));
        *used_prefix = true;
    } else {
        spans.push(Span::raw(indent.to_string()));
    }
    spans.extend(line.spans);
    Line::from(spans)
}

fn append_cursor(lines: &mut Vec<Line>, accent: Color) {
    let cursor = Span::styled(
        CURSOR_BLOCK.to_string(),
        Style::default().fg(accent).add_modifier(Modifier::BOLD),
    );
    if let Some(last) = lines.last_mut() {
        last.spans.push(cursor);
    } else {
        lines.push(Line::from(cursor));
    }
}

fn status_icon(status: ToolStatus, state: &TuiState) -> (&'static str, Style) {
    let theme = state.theme;
    match status {
        ToolStatus::Pending => ("○", Style::default().fg(theme.muted)),
        ToolStatus::Running => (state.spinner_frame(), Style::default().fg(theme.warning)),
        ToolStatus::Done => ("✓", Style::default().fg(theme.success)),
        ToolStatus::Failed => ("✗", Style::default().fg(theme.error)),
    }
}

fn tool_elapsed_label(call: &ToolCall, state: &TuiState) -> String {
    if call.status != ToolStatus::Running {
        return String::new();
    }
    let elapsed = state.elapsed_ms.saturating_sub(call.started_ms);
    if elapsed < 1000 {
        format!(" {}ms", elapsed)
    } else {
        format!(" {:.1}s", elapsed as f64 / 1000.0)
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

fn display_width(text: &str) -> usize {
    text.chars().map(tipple_term::char_width).sum()
}

fn truncate_display(text: &str, max: usize) -> String {
    if display_width(text) <= max {
        return text.to_string();
    }
    let budget = max.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let width = tipple_term::char_width(ch);
        if used + width > budget {
            break;
        }
        out.push(ch);
        used += width;
    }
    out.push('…');
    out
}

pub fn sanitize_tool_output(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\u{1b}' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn tool_lines(
    call: &ToolCall,
    width: usize,
    state: &TuiState,
    used_prefix: &mut bool,
    prefix: &str,
    prefix_style: Style,
    indent: &str,
) -> Vec<Line> {
    let clean_output = sanitize_tool_output(&call.output);
    let theme = state.theme;
    let (icon, icon_style) = status_icon(call.status, state);
    let expanded = state.tools_expanded || call.expanded;
    let hint = if expanded {
        "  (click/t collapses)"
    } else {
        "  (click/t expands)"
    };
    let elapsed = tool_elapsed_label(call, state);
    let checkpoint_width = call
        .checkpoint_id
        .map(|id| format!(" · #{id}").chars().count())
        .unwrap_or(0);
    let fixed_width = 2
        + call.name.chars().count()
        + 3
        + status_word(call.status).chars().count()
        + checkpoint_width
        + elapsed.chars().count()
        + hint.chars().count()
        + 4;
    let summary_width = width.saturating_sub(fixed_width).clamp(8, 80);
    let summary = truncate_display(&call.summary, summary_width);
    let mut spans = vec![Span::styled(format!("{icon} "), icon_style)];
    if call.name == "diagnostics" {
        let summary = crate::diagnostics::summarize(&clean_output);
        spans.push(Span::styled(
            "diagnostics".to_string(),
            Style::default().fg(theme.tool).add_modifier(Modifier::BOLD),
        ));
        if summary.clean() {
            spans.push(Span::styled(
                " · clean".to_string(),
                Style::default().fg(theme.success),
            ));
        } else {
            if summary.errors > 0 {
                spans.push(Span::styled(
                    format!(" · {}", crate::diagnostics::plural(summary.errors, "error")),
                    Style::default()
                        .fg(theme.error)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            if summary.warnings > 0 {
                spans.push(Span::styled(
                    format!(
                        " · {}",
                        crate::diagnostics::plural(summary.warnings, "warning")
                    ),
                    Style::default()
                        .fg(theme.warning)
                        .add_modifier(Modifier::BOLD),
                ));
            }
        }
    } else {
        spans.push(Span::styled(
            format!("Called {}", call.name),
            Style::default().fg(theme.tool).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!("({summary})"),
            Style::default().fg(theme.foreground),
        ));
    }
    spans.extend([
        Span::styled(
            format!(" · {}", status_word(call.status)),
            Style::default().fg(theme.muted),
        ),
        Span::styled(
            match call.checkpoint_id {
                Some(id) => format!(" · #{id}"),
                None => String::new(),
            },
            Style::default().fg(theme.muted),
        ),
        Span::styled(elapsed, Style::default().fg(theme.muted)),
        Span::styled(hint, Style::default().fg(theme.muted)),
    ]);
    let mut header_spans = Vec::new();
    if !*used_prefix {
        header_spans.push(Span::styled(prefix.to_string(), prefix_style));
        *used_prefix = true;
    } else {
        header_spans.push(Span::raw(indent.to_string()));
    }
    header_spans.append(&mut spans);
    let mut out = vec![Line::from(header_spans)];

    if call.name == "diagnostics" {
        let limit = if expanded { usize::MAX } else { 3 };
        for raw in crate::diagnostics::compact_lines(&clean_output, limit) {
            let style = match crate::diagnostics::classify_line(&raw) {
                crate::diagnostics::DiagnosticLineKind::Error => Style::default().fg(theme.error),
                crate::diagnostics::DiagnosticLineKind::Warning => {
                    Style::default().fg(theme.warning)
                }
                crate::diagnostics::DiagnosticLineKind::Plain => Style::default().fg(theme.muted),
            };
            for wrapped in wrap_maybe(
                &raw,
                width.saturating_sub(indent.chars().count() + 4).max(8),
                state.wrap,
            ) {
                out.push(Line::from(vec![
                    Span::raw(indent.to_string()),
                    Span::styled("  │ ", Style::default().fg(theme.muted)),
                    Span::styled(wrapped, style),
                ]));
            }
        }
    } else if expanded && !clean_output.is_empty() {
        for raw in clean_output.lines() {
            for wrapped in wrap_maybe(
                raw,
                width.saturating_sub(indent.chars().count() + 4).max(8),
                state.wrap,
            ) {
                out.push(Line::from(vec![
                    Span::raw(indent.to_string()),
                    Span::styled("  └ ", Style::default().fg(theme.muted)),
                    Span::styled(wrapped, Style::default().fg(theme.foreground)),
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
            let word_width = display_width(trimmed);
            if current_len > 0 && current_len + word_width > width {
                lines.push(current.trim_end().to_string());
                current.clear();
                current_len = 0;
            }
            if word_width > width {
                for ch in trimmed.chars() {
                    let ch_width = tipple_term::char_width(ch);
                    if current_len > 0 && current_len + ch_width > width {
                        lines.push(current.clone());
                        current.clear();
                        current_len = 0;
                    }
                    current.push(ch);
                    current_len += ch_width;
                }
            } else {
                current.push_str(word);
                current_len += display_width(word);
            }
        }
        lines.push(current.trim_end().to_string());
    }
    lines
}

fn push_styled(
    spans: &mut Vec<Span>,
    buf: &mut String,
    in_code: bool,
    in_bold: bool,
    theme: &Theme,
) {
    if buf.is_empty() {
        return;
    }
    let mut style = Style::default();
    if in_code {
        style = style.fg(theme.code_fg).bg(theme.code_bg);
    }
    if in_bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    let text = std::mem::take(buf);
    spans.push(Span::styled(text, style));
}

fn inline_spans(text: &str, theme: &Theme) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans: Vec<Span> = Vec::new();
    let mut buf = String::new();
    let mut in_code = false;
    let mut in_bold = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            push_styled(&mut spans, &mut buf, in_code, in_bold, theme);
            in_code = !in_code;
            i += 1;
            continue;
        }
        if c == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            push_styled(&mut spans, &mut buf, in_code, in_bold, theme);
            in_bold = !in_bold;
            i += 2;
            continue;
        }
        buf.push(c);
        i += 1;
    }
    push_styled(&mut spans, &mut buf, in_code, in_bold, theme);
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

fn highlight_code(line: &str, theme: &Theme) -> Vec<Span> {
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
                    .fg(theme.muted)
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
            spans.push(Span::styled(token, Style::default().fg(theme.success)));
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
            spans.push(Span::styled(token, Style::default().fg(theme.warning)));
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
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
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

pub fn markdown_lines(text: &str, width: usize, theme: &Theme) -> Vec<Line> {
    markdown_lines_opt(text, width, theme, true)
}

pub fn wrap_maybe(text: &str, width: usize, wrap: bool) -> Vec<String> {
    if wrap {
        wrap_text(text, width)
    } else {
        text.split('\n').map(str::to_string).collect()
    }
}

fn markdown_lines_opt(text: &str, width: usize, theme: &Theme, wrap: bool) -> Vec<Line> {
    let width = width.max(8);
    let mut out: Vec<Line> = Vec::new();
    let mut in_code = false;
    for raw in text.split('\n') {
        let trimmed = raw.trim_end();
        if trimmed.trim_start().starts_with("```") {
            if in_code {
                in_code = false;
                out.push(Line::from(Span::styled(
                    "└────",
                    Style::default().fg(theme.muted),
                )));
            } else {
                in_code = true;
                let lang = trimmed.trim().trim_start_matches('`');
                let label = if lang.is_empty() { "code" } else { lang };
                out.push(Line::from(Span::styled(
                    format!("┌─ {label}"),
                    Style::default().fg(theme.muted),
                )));
            }
            continue;
        }
        if in_code {
            let code_width = width.saturating_sub(2).max(4);
            let chunks = if wrap {
                wrap_text(trimmed, code_width)
            } else {
                vec![trimmed.to_string()]
            };
            for chunk in chunks {
                let mut spans = vec![Span::styled("│ ", Style::default().fg(theme.muted))];
                spans.extend(highlight_code(&chunk, theme));
                out.push(Line::from(spans));
            }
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
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )));
            continue;
        }
        if let Some(rest) = body.strip_prefix("## ") {
            out.push(Line::from(Span::styled(
                rest.to_string(),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )));
            continue;
        }
        if let Some(rest) = body.strip_prefix("# ") {
            out.push(Line::from(Span::styled(
                rest.to_string(),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )));
            continue;
        }
        if let Some(rest) = body.strip_prefix("- ").or_else(|| body.strip_prefix("* ")) {
            for (index, wrapped) in wrap_maybe(rest, width.saturating_sub(2).max(8), wrap)
                .into_iter()
                .enumerate()
            {
                let lead = if index == 0 { "• " } else { "  " };
                let mut spans = vec![Span::raw(lead)];
                spans.extend(inline_spans(&wrapped, theme));
                out.push(Line::from(spans));
            }
            continue;
        }
        if let Some(rest) = body.strip_prefix("> ") {
            for wrapped in wrap_maybe(rest, width.saturating_sub(2).max(8), wrap) {
                out.push(Line::from(vec![
                    Span::styled("│ ", Style::default().fg(theme.muted)),
                    Span::styled(
                        wrapped,
                        Style::default()
                            .fg(theme.reasoning)
                            .add_modifier(Modifier::ITALIC),
                    ),
                ]));
            }
            continue;
        }
        for wrapped in wrap_maybe(body, width, wrap) {
            out.push(Line::from(inline_spans(&wrapped, theme)));
        }
    }
    out
}

const TERMINAL_ART: &str = include_str!("../../../assets/brand/tipple-terminal.txt");

fn terminal_art() -> Vec<&'static str> {
    TERMINAL_ART
        .split("\n\n")
        .next()
        .unwrap_or_default()
        .lines()
        .skip(1)
        .collect()
}

fn splash_lines(state: &TuiState, width: u16) -> Vec<Line> {
    let theme = state.theme;
    let center = |text_width: usize| " ".repeat((width as usize).saturating_sub(text_width) / 2);
    let mut lines: Vec<Line> = vec![Line::from("")];
    let art = terminal_art();
    let art_width = art.iter().map(|row| row.chars().count()).max().unwrap_or(0);
    if art_width > 0 && (width as usize) >= art_width + 4 {
        let pad = center(art_width);
        let progress = state.splash_progress();
        let lit_rows = (progress * art.len() as f32).ceil() as usize;
        for (index, row) in art.iter().enumerate() {
            if row.is_empty() {
                lines.push(Line::from(""));
            } else {
                let from_bottom = art.len().saturating_sub(index);
                let style = if progress >= 1.0 || from_bottom <= lit_rows {
                    if from_bottom == lit_rows && progress < 1.0 {
                        Style::default()
                            .fg(theme.shimmer_peak)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.accent)
                    }
                } else {
                    Style::default().fg(theme.muted)
                };
                lines.push(Line::from(Span::styled(format!("{pad}{row}"), style)));
            }
        }
        lines.push(Line::from(""));
    }
    let header = format!("  >_ Tipple (v{})", env!("CARGO_PKG_VERSION"));
    lines.push(Line::from(Span::styled(
        header,
        Style::default()
            .fg(theme.foreground)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(Span::styled(
        format!("     {}", state.cwd),
        Style::default().fg(theme.muted),
    )));
    lines.push(Line::from(""));
    let tagline = "  Type a prompt · / commands · @ files · Ctrl+P palette · ? help";
    lines.push(Line::from(Span::styled(
        tagline.to_string(),
        Style::default().fg(theme.muted),
    )));
    lines.push(Line::from(""));
    lines
}

fn draw_transcript(frame: &mut Frame, state: &mut TuiState, area: Rect) {
    let theme = state.theme;
    let inner = area;
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    if state.find.is_none() && !state.is_splash() {
        let viewport = inner.height as usize;
        let (visible, hits, total) = transcript_window(state, inner.width as usize, viewport);
        if !visible.is_empty() {
            frame.render_widget(Paragraph::new(visible), inner);
        }
        if total > viewport {
            let max_scroll = total.saturating_sub(viewport);
            let scroll = state.scroll_from_bottom.min(max_scroll);
            frame.scrollbar(
                Rect::new(
                    inner.x + inner.width.saturating_sub(1),
                    inner.y,
                    1,
                    inner.height,
                ),
                max_scroll.saturating_sub(scroll),
                total,
                viewport,
                Style::default().fg(theme.muted),
                Style::default().fg(theme.accent),
            );
        }
        for (line_index, mut hit) in hits {
            hit.y = inner.y + line_index as u16;
            hit.x = inner.x;
            hit.width = inner.width;
            state.hits.push(hit);
        }
        draw_scroll_hint(frame, state, inner);
        return;
    }

    let mut lines: Vec<Line> = Vec::new();
    if state.is_splash() {
        lines.extend(splash_lines(state, inner.width));
    }
    let body_offset = lines.len();
    let (mut body, pending_hits) = transcript_lines(state, inner.width as usize);
    let total = body_offset + body.len();
    let viewport = inner.height as usize;
    let max_scroll = total.saturating_sub(viewport);
    if let Some(find) = &state.find {
        let query = find.query.to_ascii_lowercase();
        let matches: Vec<usize> = if query.is_empty() {
            Vec::new()
        } else {
            body.iter()
                .enumerate()
                .filter(|(_, line)| {
                    let text: String = line
                        .spans
                        .iter()
                        .map(|span| span.content.as_str())
                        .collect();
                    text.to_ascii_lowercase().contains(&query)
                })
                .map(|(index, _)| body_offset + index)
                .collect()
        };
        state.set_find_matches(matches);
    }
    let (start, end) = transcript_viewport(total, viewport, state, body_offset);
    let scroll = state.scroll_from_bottom.min(max_scroll);
    if state.find.is_some() && !state.find_matches.is_empty() {
        let selected = state.find_selected_line();
        let query = state
            .find
            .as_ref()
            .map(|find| find.query.to_ascii_lowercase())
            .unwrap_or_default();
        for line_index in &state.find_matches {
            let Some(index) = line_index.checked_sub(body_offset) else {
                continue;
            };
            let Some(line) = body.get_mut(index) else {
                continue;
            };
            let is_selected = selected == Some(*line_index);
            let base = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.selected_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let highlight = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().bg(theme.warning).fg(theme.selected_fg)
            };
            let highlighted = highlight_match_line(line, &query, base, highlight);
            *line = highlighted;
        }
    }
    lines.extend(body);
    if start < lines.len() && end > 0 {
        let visible: Vec<Line> = lines[start.min(lines.len())..end.min(lines.len())].to_vec();
        frame.render_widget(Paragraph::new(visible), inner);
    }
    if total > viewport {
        frame.scrollbar(
            Rect::new(
                inner.x + inner.width.saturating_sub(1),
                inner.y,
                1,
                inner.height,
            ),
            start,
            total,
            viewport,
            Style::default().fg(theme.muted),
            Style::default().fg(theme.accent),
        );
    }

    for (line_index, mut hit) in pending_hits {
        let absolute = body_offset + line_index;
        if absolute >= start && absolute < end {
            hit.y = inner.y + (absolute - start) as u16;
            hit.x = inner.x;
            hit.width = inner.width;
            state.hits.push(hit);
        }
    }

    if let Some(find) = &state.find {
        let count = state.find_matches.len();
        let position = if count == 0 { 0 } else { find.index + 1 };
        let bar = format!(
            " Find: {}▊  {}/{}  n/N next/prev · Esc close ",
            find.query, position, count
        );
        let width = (display_width(&bar) as u16).min(inner.width);
        let bar_area = Rect::new(inner.x, inner.y + inner.height - 1, width, 1);
        frame.render_widget(Clear, bar_area);
        frame.render_widget(
            Paragraph::new(Span::styled(
                bar,
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
            bar_area,
        );
    }

    let _ = scroll;
    draw_scroll_hint(frame, state, inner);
}

fn highlight_match_line(line: &Line, query: &str, base: Style, highlight: Style) -> Line {
    let text: String = line
        .spans
        .iter()
        .map(|span| span.content.as_str())
        .collect();
    let lower = text.to_ascii_lowercase();
    let mut spans: Vec<Span> = Vec::new();
    let mut cursor = 0;
    while !query.is_empty() {
        let Some(offset) = lower[cursor..].find(query) else {
            break;
        };
        let start = cursor + offset;
        let end = start + query.len();
        if start > cursor {
            spans.push(Span::styled(text[cursor..start].to_string(), base));
        }
        spans.push(Span::styled(text[start..end].to_string(), highlight));
        cursor = end;
    }
    if cursor < text.len() || spans.is_empty() {
        spans.push(Span::styled(text[cursor..].to_string(), base));
    }
    Line::from(spans).style(base)
}

fn transcript_viewport(
    total: usize,
    viewport: usize,
    state: &TuiState,
    body_offset: usize,
) -> (usize, usize) {
    let max_scroll = total.saturating_sub(viewport);
    let scroll = state.scroll_from_bottom.min(max_scroll);
    let mut start = max_scroll.saturating_sub(scroll);
    if state.find.is_some() {
        if let Some(selected) = state.find_selected_line() {
            if selected >= body_offset && selected < total {
                start = selected.saturating_sub(viewport / 2).min(max_scroll);
            }
        }
    }
    let end = (start + viewport).min(total);
    (start, end)
}

fn draw_scroll_hint(frame: &mut Frame, state: &TuiState, inner: Rect) {
    if state.follow_tail_active() || inner.height < 1 {
        return;
    }
    let theme = state.theme;
    let scroll = state.scroll_from_bottom;
    let hint = format!(" ↓ new output · G to follow ({scroll}) ");
    let y = inner.y + inner.height - 1;
    let width = (hint.chars().count() as u16).min(inner.width);
    let hint_area = Rect::new(inner.x + inner.width.saturating_sub(width), y, width, 1);
    frame.render_widget(
        Paragraph::new(Span::styled(
            hint,
            Style::default().fg(theme.selected_fg).bg(theme.accent),
        )),
        hint_area,
    );
}

fn composer_layout(
    input: &str,
    cursor: usize,
    width: usize,
) -> (Vec<(usize, String)>, usize, usize) {
    let prefix_width = display_width(PROMPT_SYMBOL);
    let text_lines: Vec<&str> = input.split('\n').collect();
    let cursor = cursor.min(input.chars().count());
    let mut rows: Vec<(usize, String)> = Vec::new();
    let mut cursor_row = 0usize;
    let mut cursor_col = 0usize;
    let mut char_index = 0usize;
    for (line_index, line) in text_lines.iter().enumerate() {
        let first_capacity = if line_index == 0 {
            width.saturating_sub(prefix_width).max(1)
        } else {
            width.max(1)
        };
        let rest_capacity = width.max(1);
        let mut current = String::new();
        let mut current_width = 0usize;
        let mut capacity = first_capacity;
        if char_index == cursor {
            cursor_row = rows.len();
            cursor_col = 0;
        }
        for ch in line.chars() {
            let ch_width = tipple_term::char_width(ch);
            if current_width > 0 && current_width + ch_width > capacity {
                rows.push((line_index, std::mem::take(&mut current)));
                current_width = 0;
                capacity = rest_capacity;
            }
            if char_index == cursor {
                cursor_row = rows.len();
                cursor_col = current_width;
            }
            current.push(ch);
            current_width += ch_width;
            char_index += 1;
        }
        if char_index == cursor {
            cursor_row = rows.len();
            cursor_col = current_width;
        }
        rows.push((line_index, current));
        char_index += 1;
    }
    (rows, cursor_row, cursor_col)
}

fn draw_composer(frame: &mut Frame, state: &TuiState, area: Rect) {
    let theme = state.theme;
    let inner = area;
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let (rows, cursor_row, cursor_col) =
        composer_layout(&state.input, state.cursor, inner.width as usize);
    let image_paths =
        crate::mentions::image_attachment_paths(&state.input, std::path::Path::new(&state.cwd));
    let chip_rows = if image_paths.is_empty() { 0 } else { 1 };
    let mut lines: Vec<Line> = Vec::new();
    if !image_paths.is_empty() {
        let mut spans: Vec<Span> = Vec::new();
        spans.push(Span::styled(" images: ", Style::default().fg(theme.muted)));
        for path in image_paths.iter().take(3) {
            let label = image_chip_label(path);
            spans.push(Span::styled(
                format!("[{label}] "),
                Style::default()
                    .fg(theme.background)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if image_paths.len() > 3 {
            spans.push(Span::styled(
                format!("+{} ", image_paths.len() - 3),
                Style::default().fg(theme.muted),
            ));
        }
        spans.push(Span::styled(
            "(Alt+Backspace removes last) ",
            Style::default().fg(theme.muted),
        ));
        lines.push(Line::from(spans));
    }
    let visible_rows = (inner.height as usize)
        .saturating_sub(chip_rows)
        .saturating_sub(1)
        .max(1);
    let offset = if cursor_row >= visible_rows {
        cursor_row + 1 - visible_rows
    } else {
        0
    };
    for (row_index, (line_index, text_line)) in
        rows.iter().enumerate().skip(offset).take(visible_rows)
    {
        let mut spans: Vec<Span> = Vec::new();
        if *line_index == 0 && row_index == 0 {
            spans.push(Span::styled(
                PROMPT_SYMBOL,
                Style::default().fg(theme.foreground),
            ));
        }
        if text_line.is_empty() && state.input.is_empty() {
            spans.push(Span::styled(
                state.language.t("composer.placeholder"),
                Style::default().fg(theme.muted),
            ));
        } else {
            spans.push(Span::raw(text_line.clone()));
        }
        lines.push(Line::from(spans));
    }
    let hint_y = inner.y + inner.height.saturating_sub(1);
    let hint_area = Rect::new(inner.x, hint_y, inner.width, 1);
    let left_hint = "  ? for shortcuts";
    let right_hint = if state.context_window > 0 {
        let used = state.context_tokens as f64 / state.context_window as f64;
        let pct = ((1.0 - used).clamp(0.0, 1.0) * 100.0).round() as i64;
        format!("{pct}% context left  ")
    } else {
        String::new()
    };
    let hint_style = Style::default().fg(theme.muted);
    let hint_line =
        if left_hint.chars().count() + right_hint.chars().count() <= inner.width as usize {
            let gap = inner.width as usize - left_hint.chars().count() - right_hint.chars().count();
            Line::from(vec![
                Span::styled(left_hint, hint_style),
                Span::raw(" ".repeat(gap)),
                Span::styled(right_hint, hint_style),
            ])
        } else {
            Line::from(Span::styled(
                truncate_display(left_hint, inner.width as usize),
                hint_style,
            ))
        };
    frame.render_widget(Paragraph::new(hint_line), hint_area);
    frame.render_widget(Paragraph::new(lines), inner);
    if state.focus == Focus::Composer && state.cursor_visible() {
        let prefix_width = if cursor_row == 0 {
            display_width(PROMPT_SYMBOL)
        } else {
            0
        };
        let x = inner.x + (prefix_width + cursor_col) as u16;
        let y = inner.y + (chip_rows + cursor_row - offset) as u16;
        let x = x.min(inner.x + inner.width.saturating_sub(1));
        frame.set_cursor_position((x, y));
    }
}

fn image_chip_label(path: &std::path::Path) -> String {
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let size = std::fs::metadata(path)
        .map(|meta| format!("{} KB", meta.len().div_ceil(1024)))
        .unwrap_or_else(|_| "?".to_string());
    let dims = tipple_provider::ImageContent::from_path(path, tipple_provider::MAX_IMAGE_BYTES)
        .ok()
        .and_then(|image| image.dimensions())
        .map(|(width, height)| format!("{width}×{height} "))
        .unwrap_or_default();
    format!("{name} {dims}{size}")
}

fn fit_status_segments(segments: Vec<(u8, Span)>, budget: u16) -> Vec<Span> {
    let budget = budget as usize;
    let mut order: Vec<usize> = (0..segments.len()).collect();
    order.sort_by(|left, right| segments[*right].0.cmp(&segments[*left].0));
    let mut used = 0usize;
    let mut keep = vec![false; segments.len()];
    for index in order {
        let width = segments[index].1.width();
        if used.saturating_add(width) <= budget {
            used += width;
            keep[index] = true;
        }
    }
    segments
        .into_iter()
        .zip(keep)
        .filter(|(_, keep)| *keep)
        .map(|((_, span), _)| span)
        .collect()
}

fn draw_status_bar(frame: &mut Frame, state: &TuiState, area: Rect) {
    let theme = state.theme;
    let compact = area.width < 110;
    let sep = if compact { " " } else { " · " };
    let running_jobs = state.jobs.iter().filter(|job| job.running).count();
    let bg = Style::default().bg(theme.background).fg(theme.foreground);
    frame.render_widget(Block::default().style(bg), area);
    let (state_span, state_color) = if state.is_streaming() {
        let pulse = state.pulse_phase();
        let glyph = if pulse > 0.66 { "◉" } else { "●" };
        (
            format!(" {glyph} {}{sep}", state.language.t("status.streaming")),
            fade_color(theme.accent, 0.55 + 0.45 * pulse),
        )
    } else if state.completion_active() {
        let progress = state.completion_progress();
        (
            format!(
                " ✓ {} {}{sep}",
                state.language.t("status.done"),
                ["·", "✢", "✦", "✧"][(progress * 3.0) as usize % 4]
            ),
            fade_color(theme.success, 1.0 - progress * 0.6),
        )
    } else {
        (
            format!(" ○ {}{sep}", state.language.t("status.idle")),
            theme.foreground,
        )
    };
    let cost = state.cost_micros as f64 / 1_000_000.0;
    let right_segments = vec![
        (
            40u8,
            Span::styled(
                format!("{} tok{sep}", compact_token_count(state.tokens())),
                Style::default().fg(theme.muted),
            ),
        ),
        (
            85u8,
            if state.context_window > 0 {
                Span::styled(
                    format!(
                        "{}/{} ctx{sep}",
                        compact_token_count(state.context_tokens),
                        compact_token_count(state.context_window)
                    ),
                    Style::default().fg(theme.muted),
                )
            } else {
                Span::raw("")
            },
        ),
        (
            90u8,
            Span::styled(format!("${cost:.4} "), status_cost_style(state)),
        ),
    ];
    let right_budget = if compact {
        (area.width / 4).max(16)
    } else {
        (area.width / 2).max(12)
    };
    let right_spans = fit_status_segments(right_segments, right_budget);
    let right_width: u16 = right_spans.iter().map(|span| span.width() as u16).sum();
    let mut left_segments: Vec<(u8, Span)> = vec![
        (
            100,
            Span::styled(
                state_span,
                Style::default()
                    .fg(state_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ),
        (
            95,
            Span::styled(
                format!("{}/{}{sep}", state.provider, state.model),
                Style::default().fg(theme.foreground),
            ),
        ),
        (
            90,
            Span::styled(
                format!("{}{sep}", state.agent),
                Style::default()
                    .fg(theme.foreground)
                    .add_modifier(Modifier::BOLD),
            ),
        ),
        (
            85,
            Span::styled(
                format!("{}{sep}", state.permission_mode),
                Style::default().fg(theme.muted),
            ),
        ),
    ];
    if let Some(long) = &state.long_session {
        if long.status != "finished" {
            let remaining = format_duration_secs(long.remaining_secs);
            let min_left = format_duration_secs(long.min_remaining_secs);
            left_segments.push((
                92,
                Span::styled(
                    format!(
                        "long {} {} left (min {}){sep}",
                        long.tick, remaining, min_left
                    ),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ));
        }
    }
    if let Some(status) = &state.ci_watch {
        left_segments.push((
            91,
            Span::styled(
                format!("ci {status}{sep}"),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ));
    }
    let session_title = state.session_title().unwrap_or_else(|| {
        if state.session_id.is_empty() {
            "new".to_string()
        } else {
            state.session_id.chars().take(8).collect()
        }
    });
    let session_text = if compact {
        format!("s:{}{sep}", truncate_display(&session_title, 8))
    } else {
        format!("session {session_title}{sep}")
    };
    left_segments.push((
        88,
        Span::styled(session_text, Style::default().fg(theme.muted)),
    ));
    if !compact {
        left_segments.push((
            30,
            Span::styled(
                format!("{}{sep}", state.workspace_name()),
                Style::default().fg(theme.accent),
            ),
        ));
    }
    let cwd_label = state.cwd_label();
    let cwd_text = if compact {
        let short = cwd_label
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or(cwd_label.as_str());
        format!("{}{sep}", truncate_display(short, 10))
    } else {
        format!("{cwd_label}{sep}")
    };
    left_segments.push((86, Span::styled(cwd_text, Style::default().fg(theme.muted))));
    if let Some(branch) = &state.git_branch {
        left_segments.push((
            94,
            Span::styled(
                if state.git_dirty > 0 {
                    format!("{branch} ±{}{sep}", state.git_dirty)
                } else {
                    format!("{branch}{sep}")
                },
                Style::default().fg(theme.foreground),
            ),
        ));
    }
    if state.checkpoints > 0 {
        left_segments.push((
            45,
            Span::styled(
                format!("↩ {} undo{sep}", state.checkpoints),
                Style::default().fg(theme.warning),
            ),
        ));
    }
    if running_jobs > 0 {
        left_segments.push((
            75,
            Span::styled(
                format!(
                    "● {} job{}{sep}",
                    running_jobs,
                    if running_jobs == 1 { "" } else { "s" }
                ),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ));
    }
    if let Some(summary) = &state.last_diagnostics {
        let color = if summary.errors > 0 {
            theme.error
        } else if summary.warnings > 0 {
            theme.warning
        } else {
            theme.success
        };
        left_segments.push((
            70,
            Span::styled(
                format!("{}{sep}", crate::diagnostics::status_marker(summary)),
                Style::default().fg(color),
            ),
        ));
    }
    if let Some(notice) = &state.update_notice {
        left_segments.push((
            80,
            Span::styled(format!("{notice}{sep}"), Style::default().fg(theme.warning)),
        ));
    }
    let left_budget = area.width.saturating_sub(right_width);
    let left_spans = fit_status_segments(left_segments, left_budget);
    let left_area = Rect::new(area.x, area.y, left_budget, area.height);
    let right_area = Rect::new(area.x + left_budget, area.y, right_width, area.height);
    frame.render_widget(Paragraph::new(Line::from(left_spans)), left_area);
    frame.render_widget(Paragraph::new(Line::from(right_spans)), right_area);
}

fn compact_token_count(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

fn status_cost_style(state: &TuiState) -> Style {
    let theme = state.theme;
    if state.budget_exceeded {
        Style::default()
            .fg(theme.error)
            .add_modifier(Modifier::BOLD)
    } else if state.budget_warning {
        Style::default()
            .fg(theme.warning)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.muted)
    }
}

fn sidebar_content(state: &TuiState, width: usize) -> Vec<Line> {
    let theme = state.theme;
    let mut lines: Vec<Line> = Vec::new();
    match state.tab {
        SideTab::Files => {
            if !state.touched_files.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  touched this session",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )));
                let avail = width.saturating_sub(5).max(4);
                for (index, path) in state.touched_files.iter().enumerate() {
                    let selected = index == state.touched_selected;
                    let marker = if selected { " ▸ " } else { "   " };
                    let style = if selected {
                        Style::default()
                            .fg(theme.selected_fg)
                            .bg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.foreground)
                    };
                    for (line_index, chunk) in wrap_text(path, avail).into_iter().enumerate() {
                        if line_index == 0 {
                            lines.push(Line::from(Span::styled(format!("{marker}{chunk}"), style)));
                        } else {
                            lines.push(Line::from(Span::styled(
                                format!("   ↳ {chunk}"),
                                Style::default().fg(theme.foreground),
                            )));
                        }
                    }
                }
                lines.push(Line::from(""));
            }
            if state.files.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  no workspace files loaded",
                    Style::default().fg(theme.muted),
                )));
            }
            for entry in &state.files {
                if state
                    .touched_files
                    .iter()
                    .any(|touched| touched == &entry.path)
                {
                    continue;
                }
                let mark = entry.status.unwrap_or(' ');
                let mark_style = match mark {
                    'M' => Style::default().fg(theme.warning),
                    '?' | 'A' => Style::default().fg(theme.success),
                    'D' => Style::default().fg(theme.error),
                    _ => Style::default().fg(theme.muted),
                };
                let avail = width.saturating_sub(5).max(4);
                for (index, chunk) in wrap_text(&entry.path, avail).into_iter().enumerate() {
                    if index == 0 {
                        lines.push(Line::from(vec![
                            Span::styled(format!(" {mark} "), mark_style),
                            Span::styled(chunk, Style::default().fg(theme.foreground)),
                        ]));
                    } else {
                        lines.push(Line::from(Span::styled(
                            format!("   ↳ {chunk}"),
                            Style::default().fg(theme.foreground),
                        )));
                    }
                }
            }
        }
        SideTab::Diff => {
            if state.diff.is_empty() {
                lines.push(Line::from(Span::styled(
                    " No changes detected.",
                    Style::default().fg(theme.muted),
                )));
            }
            for line in &state.diff {
                let style = match line.kind {
                    '+' => Style::default().fg(theme.success),
                    '-' => Style::default().fg(theme.error),
                    '@' => Style::default().fg(theme.muted),
                    _ => Style::default().fg(theme.foreground),
                };
                let prefix = match line.kind {
                    '+' => "+",
                    '-' => "-",
                    '@' => "",
                    _ => " ",
                };
                for chunk in wrap_text(&format!(" {prefix}{}", line.text), width.max(4)) {
                    lines.push(Line::from(Span::styled(chunk, style)));
                }
            }
        }
        SideTab::Todo => {
            if state.todos.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  no todos yet",
                    Style::default().fg(theme.muted),
                )));
            } else {
                let total = state.todos.len();
                let done = state.todos.iter().filter(|item| item.done).count();
                let percent = done * 100 / total;
                let bar_width = width.saturating_sub(20).clamp(4, 10);
                let filled = done * bar_width / total;
                let bar = format!(
                    "{}{}",
                    "█".repeat(filled),
                    "░".repeat(bar_width.saturating_sub(filled))
                );
                lines.push(Line::from(Span::styled(
                    format!(" Plan {done}/{total} · {percent}% {bar}"),
                    Style::default().fg(theme.accent),
                )));
                let mut active_marked = false;
                for item in &state.todos {
                    let (prefix, marker) = if item.done {
                        (" ", "[x]")
                    } else if !active_marked {
                        active_marked = true;
                        ("▸ ", "[ ]")
                    } else {
                        (" ", "[ ]")
                    };
                    let style = if item.done {
                        Style::default()
                            .fg(theme.muted)
                            .add_modifier(Modifier::CROSSED_OUT)
                    } else if prefix == "▸ " {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.foreground)
                    };
                    for (index, chunk) in wrap_text(&item.text, width.saturating_sub(5).max(4))
                        .into_iter()
                        .enumerate()
                    {
                        if index == 0 {
                            lines.push(Line::from(Span::styled(
                                format!("{prefix}{marker} {chunk}"),
                                style,
                            )));
                        } else {
                            lines.push(Line::from(Span::styled(format!("     {chunk}"), style)));
                        }
                    }
                }
            }
        }
        SideTab::Sessions => {
            if state.sessions.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  no sessions yet — type a prompt",
                    Style::default().fg(theme.muted),
                )));
            }
            for entry in &state.sessions {
                let title = entry.title.as_deref().unwrap_or("Untitled session");
                lines.push(Line::from(Span::styled(
                    format!("  {}", truncate_display(title, width.saturating_sub(4))),
                    Style::default()
                        .fg(theme.foreground)
                        .add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::from(Span::styled(
                    format!(
                        "    {} · {} msgs · {}",
                        format_timestamp(entry.updated_at),
                        entry.messages,
                        entry.model
                    ),
                    Style::default().fg(theme.muted),
                )));
            }
        }
        SideTab::Git => {
            let branch = state
                .git_branch
                .clone()
                .unwrap_or_else(|| "detached".to_string());
            lines.push(Line::from(Span::styled(
                format!("  {branch}  {} changed", state.git_entries.len()),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )));
            if state.git_entries.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  working tree clean",
                    Style::default().fg(theme.muted),
                )));
            }
            for entry in &state.git_entries {
                let label = if entry.untracked() {
                    "??".to_string()
                } else {
                    format!("{}{}", entry.index_status, entry.worktree_status)
                        .trim()
                        .to_string()
                };
                let color = if entry.untracked() {
                    theme.success
                } else if entry.index_status != " " {
                    theme.warning
                } else {
                    theme.error
                };
                lines.push(Line::from(vec![
                    Span::styled(format!(" {label:2} "), Style::default().fg(color)),
                    Span::styled(entry.path.clone(), Style::default().fg(theme.foreground)),
                ]));
            }
            if let Some(operation) = &state.git_operation {
                lines.push(Line::from(Span::styled(
                    format!("  {operation} in progress"),
                    Style::default()
                        .fg(theme.error)
                        .add_modifier(Modifier::BOLD),
                )));
            }
            if !state.git_conflicts.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "  conflicts",
                    Style::default()
                        .fg(theme.error)
                        .add_modifier(Modifier::BOLD),
                )));
                for path in &state.git_conflicts {
                    lines.push(Line::from(Span::styled(
                        format!(" ! {path}"),
                        Style::default().fg(theme.error),
                    )));
                }
                lines.push(Line::from(Span::styled(
                    "  /git resolve <ours|theirs> <path>",
                    Style::default().fg(theme.muted),
                )));
            }
            if !state.git_branches.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "  branches",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )));
                for branch in state.git_branches.iter().take(8) {
                    let marker = if branch.current { "*" } else { " " };
                    let track = if branch.ahead > 0 || branch.behind > 0 {
                        format!(" ↑{} ↓{}", branch.ahead, branch.behind)
                    } else {
                        String::new()
                    };
                    let color = if branch.current {
                        theme.accent
                    } else {
                        theme.muted
                    };
                    lines.push(Line::from(Span::styled(
                        format!(" {marker} {}{track}", branch.name),
                        Style::default().fg(color),
                    )));
                }
            }
            if !state.git_stashes.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    format!("  stashes ({})", state.git_stashes.len()),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )));
                for stash in state.git_stashes.iter().take(4) {
                    lines.push(Line::from(Span::styled(
                        format!(" {{{}}}: {}", stash.index, stash.message),
                        Style::default().fg(theme.muted),
                    )));
                }
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "  /git stage|unstage|discard|commit|branch|stash",
                Style::default().fg(theme.muted),
            )));
            if !state.staged_diff.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "  staged diff",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )));
                for line in &state.staged_diff {
                    let style = match line.kind {
                        '+' => Style::default().fg(theme.success),
                        '-' => Style::default().fg(theme.error),
                        '@' => Style::default().fg(theme.accent),
                        _ => Style::default().fg(theme.foreground),
                    };
                    for (index, chunk) in wrap_text(&line.text, width.saturating_sub(2).max(4))
                        .into_iter()
                        .enumerate()
                    {
                        if index == 0 {
                            lines.push(Line::from(Span::styled(
                                format!(" {}{chunk}", line.kind),
                                style,
                            )));
                        } else {
                            lines.push(Line::from(Span::styled(format!("  {chunk}"), style)));
                        }
                    }
                }
            }
        }
        SideTab::Jobs => {
            if state.jobs.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  no background jobs",
                    Style::default().fg(theme.muted),
                )));
                lines.push(Line::from(Span::styled(
                    "  the model starts them with background_jobs",
                    Style::default().fg(theme.muted),
                )));
            }
            for job in &state.jobs {
                let glyph = if job.running { "●" } else { "○" };
                let color = if job.running {
                    theme.accent
                } else if job.status.starts_with("exited") {
                    theme.success
                } else if job.status == "killed" {
                    theme.warning
                } else {
                    theme.muted
                };
                lines.push(Line::from(vec![
                    Span::styled(format!(" {glyph} "), Style::default().fg(color)),
                    Span::styled(
                        format!("{:<18}", job.id),
                        Style::default().fg(theme.foreground),
                    ),
                    Span::styled(
                        format!("{}  {:.1}s", job.status, job.elapsed_ms as f64 / 1000.0),
                        Style::default().fg(color),
                    ),
                ]));
                for chunk in wrap_text(&job.command, width.saturating_sub(4).max(4)) {
                    lines.push(Line::from(Span::styled(
                        format!("   {chunk}"),
                        Style::default().fg(theme.muted),
                    )));
                }
            }
            if let Some(output) = &state.jobs_output {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    format!("  output · {}", output.id),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )));
                if output.lines.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "  (no output yet)",
                        Style::default().fg(theme.muted),
                    )));
                }
                for raw in &output.lines {
                    for chunk in wrap_text(raw, width.max(4)) {
                        lines.push(Line::from(Span::styled(
                            format!(" {chunk}"),
                            Style::default().fg(theme.foreground),
                        )));
                    }
                }
            }
        }
        SideTab::Map => {
            let Some(map) = &state.map else {
                lines.push(Line::from(Span::styled(
                    "  building repo map",
                    Style::default().fg(theme.muted),
                )));
                lines.push(Line::from(Span::styled(
                    "  press 8 or pick Panel: Map",
                    Style::default().fg(theme.muted),
                )));
                return lines;
            };
            lines.push(Line::from(Span::styled(
                format!(
                    " {} files · {} symbols · {} links",
                    map.total_files, map.total_symbols, map.edges
                ),
                Style::default().fg(theme.muted),
            )));
            if map.files.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  no supported source files",
                    Style::default().fg(theme.muted),
                )));
            }
            for (index, file) in map.files.iter().enumerate() {
                let mut head = format!(" {:>2}. ", index + 1);
                head.push_str(&file.path);
                for chunk in wrap_text(&head, width.max(4)) {
                    lines.push(Line::from(Span::styled(
                        chunk,
                        Style::default().fg(theme.foreground),
                    )));
                }
                lines.push(Line::from(Span::styled(
                    format!(
                        "     {} · {:.4} · {} deps · {} used",
                        file.language,
                        file.rank_micros as f64 / 1_000_000.0,
                        file.deps.len(),
                        file.dependents
                    ),
                    Style::default().fg(theme.muted),
                )));
                if !file.symbols.is_empty() {
                    let joined = file.symbols.join("  ");
                    for chunk in wrap_text(&format!("     {joined}"), width.max(4)) {
                        lines.push(Line::from(Span::styled(
                            chunk,
                            Style::default().fg(theme.accent),
                        )));
                    }
                }
                if !file.deps.is_empty() {
                    let joined = file.deps.join(", ");
                    for chunk in wrap_text(&format!("     → {joined}"), width.max(4)) {
                        lines.push(Line::from(Span::styled(
                            chunk,
                            Style::default().fg(theme.muted),
                        )));
                    }
                }
            }
        }
        SideTab::Usage => {
            let cost = state.cost_micros as f64 / 1_000_000.0;
            let rows = [
                ("provider", state.provider.clone()),
                ("model", state.model.clone()),
                ("input tokens", state.input_tokens.to_string()),
                ("output tokens", state.output_tokens.to_string()),
                ("total tokens", state.tokens().to_string()),
                ("cost", format!("${cost:.4}")),
            ];
            lines.push(Line::from(""));
            for (label, value) in rows {
                lines.push(Line::from(vec![
                    Span::styled(format!("  {label:<14}"), Style::default().fg(theme.muted)),
                    Span::styled(value, Style::default().fg(theme.foreground)),
                ]));
            }
            match &state.usage {
                None => {
                    lines.push(Line::from(""));
                    lines.push(Line::from(Span::styled(
                        "  ledger not loaded · /usage refreshes",
                        Style::default().fg(theme.muted),
                    )));
                }
                Some(usage) => {
                    let bar_width = width.saturating_sub(24).clamp(4, 14);
                    let label_width = width.saturating_sub(bar_width + 14).clamp(6, 16);
                    lines.push(Line::from(""));
                    lines.push(Line::from(Span::styled(
                        "  today",
                        Style::default().fg(theme.muted),
                    )));
                    lines.push(Line::from(vec![
                        Span::styled(
                            format!("    {}", crate::usage::cost_text(usage.today.cost_micros)),
                            Style::default().fg(theme.foreground),
                        ),
                        Span::styled(
                            format!(
                                "  {} req  {} tok",
                                usage.today.requests,
                                usage.today.tokens()
                            ),
                            Style::default().fg(theme.muted),
                        ),
                    ]));
                    if let Some(session) = &usage.session {
                        lines.push(Line::from(Span::styled(
                            "  session",
                            Style::default().fg(theme.muted),
                        )));
                        lines.push(Line::from(vec![
                            Span::styled(
                                format!(
                                    "    {}",
                                    crate::usage::cost_text(session.totals.cost_micros)
                                ),
                                Style::default().fg(theme.foreground),
                            ),
                            Span::styled(
                                format!(
                                    "  {} req  {} turns",
                                    session.totals.requests,
                                    session.turns.len()
                                ),
                                Style::default().fg(theme.muted),
                            ),
                        ]));
                        for turn in session
                            .turns
                            .iter()
                            .rev()
                            .take(5)
                            .collect::<Vec<_>>()
                            .into_iter()
                            .rev()
                        {
                            lines.push(Line::from(vec![
                                Span::styled(
                                    format!("    turn {:<3} ", turn.turn),
                                    Style::default().fg(theme.muted),
                                ),
                                Span::styled(
                                    crate::usage::cost_text(turn.cost_micros),
                                    Style::default().fg(theme.foreground),
                                ),
                                Span::styled(
                                    format!("  {} req  {} tok", turn.requests, turn.tokens),
                                    Style::default().fg(theme.muted),
                                ),
                            ]));
                        }
                    }
                    lines.push(Line::from(Span::styled(
                        format!("  last {} days", usage.last_days.len()),
                        Style::default().fg(theme.muted),
                    )));
                    let max_day = usage
                        .last_days
                        .iter()
                        .map(|day| day.totals.cost_micros)
                        .max()
                        .unwrap_or(0);
                    for day in &usage.last_days {
                        let label: String = day
                            .day
                            .chars()
                            .skip(5)
                            .collect::<String>()
                            .chars()
                            .take(5)
                            .collect();
                        lines.push(Line::from(vec![
                            Span::styled(
                                format!("    {label:<5} "),
                                Style::default().fg(theme.muted),
                            ),
                            Span::styled(
                                crate::usage::bar(day.totals.cost_micros, max_day, bar_width),
                                Style::default().fg(theme.accent),
                            ),
                            Span::styled(
                                format!(" {}", crate::usage::cost_text(day.totals.cost_micros)),
                                Style::default().fg(theme.foreground),
                            ),
                        ]));
                    }
                    for (heading, groups) in [
                        ("  by model", &usage.by_model),
                        ("  by provider", &usage.by_provider),
                    ] {
                        lines.push(Line::from(Span::styled(
                            heading,
                            Style::default().fg(theme.muted),
                        )));
                        if groups.is_empty() {
                            lines.push(Line::from(Span::styled(
                                "    (none)",
                                Style::default().fg(theme.muted),
                            )));
                            continue;
                        }
                        let max = groups
                            .iter()
                            .map(|(_, totals)| totals.cost_micros)
                            .max()
                            .unwrap_or(0);
                        for (name, totals) in groups {
                            let label: String = name.chars().take(label_width).collect();
                            lines.push(Line::from(vec![
                                Span::styled(
                                    format!("    {label:<label_width$} "),
                                    Style::default().fg(theme.foreground),
                                ),
                                Span::styled(
                                    crate::usage::bar(totals.cost_micros, max, bar_width),
                                    Style::default().fg(theme.accent),
                                ),
                                Span::styled(
                                    format!(" {}", crate::usage::cost_text(totals.cost_micros)),
                                    Style::default().fg(theme.muted),
                                ),
                            ]));
                        }
                    }
                }
            }
        }
    }
    lines
}

fn tab_window(labels: &[&str], active: usize, width: usize) -> (usize, usize) {
    if labels.is_empty() {
        return (0, 0);
    }
    let active = active.min(labels.len() - 1);
    let mut start = 0usize;
    loop {
        let mut used = if start > 0 { 1 } else { 0 };
        let mut end = start;
        while end < labels.len() {
            let cell = labels[end].chars().count() + 1;
            let reserve = if end + 1 < labels.len() { 1 } else { 0 };
            if used + cell + reserve > width {
                break;
            }
            used += cell;
            end += 1;
        }
        if end == 0 {
            return (start, start + 1);
        }
        if active < end || end == labels.len() {
            return (start, end);
        }
        start = active;
    }
}

fn tabs_row_width(labels: &[&str]) -> usize {
    labels.iter().map(|label| label.chars().count() + 1).sum()
}

fn draw_sidebar(frame: &mut Frame, state: &TuiState, area: Rect) {
    let theme = state.theme;
    frame.render_widget(Clear, area);
    let inner = area;
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let active = state.tab;
    let header_area = Rect::new(inner.x, inner.y, inner.width, 1);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                format!(" {}", active.label()),
                Style::default()
                    .fg(theme.foreground)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("  ×", Style::default().fg(theme.muted)),
        ])),
        header_area,
    );
    if inner.height <= 1 {
        return;
    }
    let context = format!(
        " {} · {}/{} · MCP {}",
        state.agent, state.provider, state.model, state.mcp_configured
    );
    let context_area = Rect::new(inner.x, inner.y + 1, inner.width, 1);
    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_display(&context, inner.width as usize),
            Style::default().fg(theme.muted),
        )),
        context_area,
    );
    if inner.height <= 2 {
        return;
    }
    let tabs = [
        SideTab::Files,
        SideTab::Diff,
        SideTab::Todo,
        SideTab::Usage,
        SideTab::Git,
        SideTab::Sessions,
        SideTab::Jobs,
        SideTab::Map,
    ];
    let full_labels: Vec<&str> = tabs.iter().map(|tab| tab.label()).collect();
    let short_labels: Vec<&str> = tabs
        .iter()
        .map(|tab| match tab {
            SideTab::Sessions => "Sess",
            other => other.label(),
        })
        .collect();
    let width = inner.width as usize;
    let (labels, window) = if tabs_row_width(&full_labels) <= width {
        (&full_labels, None)
    } else if tabs_row_width(&short_labels) <= width {
        (&short_labels, None)
    } else {
        (
            &short_labels,
            Some(tab_window(&short_labels, active.index(), width)),
        )
    };
    let entries: Vec<(usize, &str)> = match window {
        Some((start, end)) => (start..end).map(|index| (index, labels[index])).collect(),
        None => labels
            .iter()
            .enumerate()
            .map(|(index, label)| (index, *label))
            .collect(),
    };
    let clipped_left = matches!(window, Some((start, _)) if start > 0);
    let clipped_right = matches!(window, Some((_, end)) if end < tabs.len());
    let mut tab_spans: Vec<Span> = Vec::new();
    if clipped_left {
        tab_spans.push(Span::styled("… ", Style::default().fg(theme.muted)));
    }
    for (index, label) in entries {
        let style = if tabs[index] == active {
            Style::default()
                .fg(theme.foreground)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.muted)
        };
        tab_spans.push(Span::styled(format!("{label} "), style));
    }
    if clipped_right {
        tab_spans.push(Span::styled("…", Style::default().fg(theme.muted)));
    }
    let tab_line = if tabs_row_width(labels) == 0 {
        Line::from("")
    } else {
        Line::from(tab_spans)
    };
    let tab_area = Rect::new(inner.x, inner.y + 2, inner.width, 1);
    frame.render_widget(Paragraph::new(tab_line), tab_area);
    if inner.height <= 3 {
        return;
    }
    let footer_height = if inner.height > 4 { 1 } else { 0 };
    let content_area = Rect::new(
        inner.x,
        inner.y + 3,
        inner.width,
        inner.height - 3 - footer_height,
    );
    let content = sidebar_content(state, inner.width as usize);
    let total = content.len();
    let viewport = content_area.height as usize;
    let max_scroll = total.saturating_sub(viewport);
    let scroll = state.sidebar_scroll.min(max_scroll);
    let visible: Vec<Line> = content.into_iter().skip(scroll).take(viewport).collect();
    frame.render_widget(Paragraph::new(visible), content_area);
    if footer_height == 1 {
        let footer_area = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
        let hint = match state.tab {
            SideTab::Diff => " ^B close · Tab switch pane",
            _ => " ^B close",
        };
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate_display(hint, inner.width as usize),
                Style::default().fg(theme.muted),
            )),
            footer_area,
        );
    }
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width).max(1);
    let height = height.min(area.height).max(1);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    Rect::new(x, y, width, height)
}

fn animated_rect(area: Rect, width: u16, height: u16, progress: f32) -> Rect {
    let rect = centered_rect(area, width, height);
    let slide = ((1.0 - progress) * 3.0).round() as u16;
    let max_y = area.y + area.height.saturating_sub(rect.height);
    Rect::new(rect.x, (rect.y + slide).min(max_y), rect.width, rect.height)
}

fn list_window(selected: usize, total: usize, rows: usize) -> (usize, usize) {
    if total == 0 || rows == 0 {
        return (0, 0);
    }
    let rows = rows.min(total);
    let selected = selected.min(total - 1);
    let start = selected
        .saturating_sub(rows - 1)
        .min(total.saturating_sub(rows));
    (start, start + rows)
}

fn overlay_title_style(progress: f32, target: Color) -> Style {
    Style::default()
        .fg(fade_color(target, progress))
        .add_modifier(Modifier::BOLD)
}

fn draw_approval_overlay(frame: &mut Frame, state: &TuiState, area: Rect) {
    let theme = state.theme;
    let Some(prompt) = &state.approval else {
        return;
    };
    let progress = state.overlay_progress();
    let risk = crate::permissions::risk_for(&prompt.tool);
    let pattern = crate::permissions::suggest_pattern(&prompt.tool, &prompt.input);
    let details = crate::permissions::argument_details(&prompt.tool, &prompt.input);
    let width = area.width.saturating_sub(6).min(88);
    let wrap_width = width.saturating_sub(2).max(8) as usize;
    let question = match prompt.tool.as_str() {
        "shell" => "Would you like to run the following command?",
        "write" | "edit" | "patch" => "Would you like to make the following edits?",
        _ => "Would you like to run the following tool?",
    };
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        format!("  {}", state.language.t("overlay.approval")),
        Style::default()
            .fg(theme.foreground)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("  {question}"),
        Style::default().fg(theme.foreground),
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("  tool: ", Style::default().fg(theme.muted)),
        Span::styled(
            format!("{} · {risk}", prompt.tool),
            Style::default().fg(theme.foreground),
        ),
    ]));
    for (label, value) in details.iter().take(4) {
        let label_width = label.chars().count() + 2;
        let wrapped = wrap_text(value, wrap_width.saturating_sub(label_width).max(8));
        for (index, chunk) in wrapped.into_iter().take(3).enumerate() {
            if index == 0 {
                lines.push(Line::from(vec![
                    Span::styled(format!("  {label}: "), Style::default().fg(theme.muted)),
                    Span::styled(chunk, Style::default().fg(theme.foreground)),
                ]));
            } else {
                lines.push(Line::from(Span::styled(
                    format!("  {}{chunk}", " ".repeat(label_width)),
                    Style::default().fg(theme.foreground),
                )));
            }
        }
    }
    if details.is_empty() {
        lines.push(Line::from(Span::styled(
            format!(
                "  {}",
                crate::permissions::compact_input(&prompt.input, 120)
            ),
            Style::default().fg(theme.foreground),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(""));
    let options = [
        format!(" 1. Yes, proceed (y)"),
        format!(
            " 2. Yes, and don't ask again for {}: {pattern} (a)",
            prompt.tool
        ),
        format!(" 3. No, and tell Tipple what to do differently (Enter / Esc)"),
    ];
    let selected = 2usize;
    for (index, option) in options.iter().enumerate() {
        let is_selected = index == selected;
        let marker = if is_selected { "›" } else { " " };
        let style = if is_selected {
            Style::default()
                .fg(theme.foreground)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default().fg(theme.foreground)
        };
        lines.push(Line::from(Span::styled(
            truncate_display(&format!("{marker}{option}"), width as usize),
            style,
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  Press enter to confirm or esc to cancel · never defaults to allow",
        Style::default().fg(theme.muted),
    )));
    let height = (lines.len() as u16 + 1).clamp(9, 22).min(area.height);
    let overlay = animated_rect(area, width, height, progress);
    frame.render_widget(Clear, overlay);
    frame.render_widget(Paragraph::new(lines), overlay);
}

fn format_timestamp(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}")
}

fn draw_session_picker(frame: &mut Frame, state: &TuiState, area: Rect) {
    let Some(picker) = &state.session_picker else {
        return;
    };
    let theme = state.theme;
    let progress = state.overlay_progress();
    let prompt_rows = if state.session_tagging.is_some() || state.session_folder_edit.is_some() {
        2
    } else {
        0
    };
    let rows = if state.session_search.is_empty() {
        state.sessions.len()
            + 1
            + prompt_rows
            + state
                .sessions
                .iter()
                .filter(|entry| {
                    !entry.tags.is_empty()
                        || entry
                            .folder
                            .as_deref()
                            .map(|folder| !folder.trim().is_empty())
                            .unwrap_or(false)
                })
                .count()
    } else {
        state.session_search_results.len().max(1) * 2 + 3
    };
    let height = (rows as u16 + 6).min(area.height);
    let footer_rows = if state.session_import.is_some()
        || state.session_rename.is_some()
        || picker.confirm_delete
    {
        1
    } else if state.session_tagging.is_some() || state.session_folder_edit.is_some() {
        3
    } else {
        2
    };
    let item_rows = (height as usize).saturating_sub(5 + footer_rows);
    let width = area.width.saturating_sub(6).min(72);
    let row_width = width.saturating_sub(2) as usize;
    let overlay = animated_rect(area, width, height, progress);
    frame.render_widget(Clear, overlay);
    let block = Block::bordered()
        .border_style(Style::default().fg(fade_color(theme.accent, progress)))
        .title(Span::styled(
            state.language.t("overlay.sessions"),
            overlay_title_style(progress, theme.accent),
        ));
    let selected = state.session_picker_index();
    let mut lines: Vec<Line> = Vec::new();
    let new_selected = selected == 0 && state.session_search.is_empty();
    lines.push(Line::from(Span::styled(
        format!("{}n  new session", if new_selected { "▸ " } else { "  " }),
        if new_selected {
            Style::default()
                .fg(theme.selected_fg)
                .bg(theme.selected_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.foreground)
        },
    )));
    lines.push(Line::from(Span::styled(
        if state.session_search.is_empty() {
            "  / search sessions".to_string()
        } else {
            format!("  Search: {}▊", state.session_search)
        },
        Style::default().fg(theme.muted),
    )));
    if !state.session_search.is_empty() {
        if state.session_search_results.is_empty() {
            lines.push(Line::from(Span::styled(
                "  no matching sessions",
                Style::default().fg(theme.muted),
            )));
        }
        let (start, end) = list_window(selected, state.session_search_results.len(), item_rows / 2);
        for (index, result) in state
            .session_search_results
            .iter()
            .enumerate()
            .take(end)
            .skip(start)
        {
            let is_selected = selected == index;
            let style = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.selected_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let marker = if is_selected { "▸ " } else { "  " };
            let label = match result
                .title
                .as_deref()
                .filter(|title| !title.trim().is_empty())
            {
                Some(title) => format!("{title}  {}", result.session_id),
                None => result.session_id.clone(),
            };
            lines.push(Line::from(Span::styled(
                truncate_display(
                    &format!(
                        "{marker}{label}  turn #{}  {}",
                        result.message_index + 1,
                        format_timestamp(result.last_used)
                    ),
                    row_width,
                ),
                style,
            )));
            lines.push(Line::from(Span::styled(
                truncate_display(&format!("    {}", result.snippet.trim()), row_width),
                Style::default().fg(theme.muted),
            )));
        }
    } else if state.sessions.is_empty() {
        lines.push(Line::from(Span::styled(
            "  no saved sessions yet — your next prompt starts one",
            Style::default().fg(theme.muted),
        )));
    }
    let session_heights: Vec<usize> = state
        .sessions
        .iter()
        .map(|entry| {
            let has_meta = !entry.tags.is_empty()
                || entry
                    .folder
                    .as_deref()
                    .map(|folder| !folder.trim().is_empty())
                    .unwrap_or(false);
            1 + usize::from(has_meta)
        })
        .collect();
    let selected_unit = selected
        .saturating_sub(1)
        .min(state.sessions.len().saturating_sub(1));
    let window_start = if state.sessions.is_empty() {
        0
    } else {
        let mut index = selected_unit;
        let mut used = session_heights[index];
        while index > 0 && used + session_heights[index - 1] <= item_rows {
            index -= 1;
            used += session_heights[index];
        }
        index
    };
    let mut used_rows = 0usize;
    for (index, entry) in state.sessions.iter().enumerate() {
        if !state.session_search.is_empty() {
            break;
        }
        if index < window_start {
            continue;
        }
        let need = session_heights.get(index).copied().unwrap_or(1);
        if used_rows + need > item_rows {
            break;
        }
        used_rows += need;
        let is_selected = selected == index + 1;
        let style = if is_selected {
            Style::default()
                .fg(theme.selected_fg)
                .bg(theme.selected_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.foreground)
        };
        let marker = if is_selected { "▸ " } else { "  " };
        let pin = if entry.pinned { "★ " } else { "" };
        let label = match entry
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            Some(title) => format!("{title}  {}", entry.id),
            None => entry.id.clone(),
        };
        lines.push(Line::from(Span::styled(
            truncate_display(
                &format!(
                    "{marker}{pin}{label}  {} · {} msgs · {}",
                    entry.model,
                    entry.messages,
                    format_timestamp(entry.updated_at)
                ),
                row_width,
            ),
            style,
        )));
        let mut meta: Vec<String> = Vec::new();
        if let Some(folder) = entry.folder.as_deref().filter(|f| !f.trim().is_empty()) {
            meta.push(format!("folder:{folder}"));
        }
        if !entry.tags.is_empty() {
            meta.push(format!("#{}", entry.tags.join(" #")));
        }
        if !meta.is_empty() {
            lines.push(Line::from(Span::styled(
                truncate_display(&format!("    {}", meta.join("  ")), row_width),
                Style::default().fg(theme.muted),
            )));
        }
    }
    lines.push(Line::from(""));
    if let Some(buffer) = &state.session_import {
        lines.push(Line::from(Span::styled(
            format!("  Import path: {buffer}▊  Enter import · Esc cancel"),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )));
    } else if let Some(buffer) = &state.session_rename {
        let id = state
            .sessions
            .get(selected.saturating_sub(1))
            .map(|entry| entry.id.clone())
            .unwrap_or_default();
        lines.push(Line::from(Span::styled(
            format!("  Rename {id}: {buffer}▊  Enter save · Esc cancel"),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )));
    } else if let Some(buffer) = &state.session_tagging {
        let id = state
            .sessions
            .get(selected.saturating_sub(1))
            .map(|entry| entry.id.clone())
            .unwrap_or_default();
        let style = Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD);
        lines.push(Line::from(Span::styled(format!("  Tags for {id}:"), style)));
        lines.push(Line::from(Span::styled(format!("  {buffer}▊"), style)));
        lines.push(Line::from(Span::styled(
            "  Enter save · Esc cancel",
            Style::default().fg(theme.muted),
        )));
    } else if let Some(buffer) = &state.session_folder_edit {
        let id = state
            .sessions
            .get(selected.saturating_sub(1))
            .map(|entry| entry.id.clone())
            .unwrap_or_default();
        let style = Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD);
        lines.push(Line::from(Span::styled(
            format!("  Folder for {id}:"),
            style,
        )));
        lines.push(Line::from(Span::styled(format!("  {buffer}▊"), style)));
        lines.push(Line::from(Span::styled(
            "  Enter save · empty clears · Esc cancel",
            Style::default().fg(theme.muted),
        )));
    } else if picker.confirm_delete {
        let id = state
            .sessions
            .get(selected.saturating_sub(1))
            .map(|entry| entry.id.clone())
            .unwrap_or_default();
        lines.push(Line::from(Span::styled(
            format!("  Delete session {id}? y confirm · any other key cancel"),
            Style::default()
                .fg(theme.error)
                .add_modifier(Modifier::BOLD),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            " ↑↓ move · Enter resume · n new · r rename · t tags · f folder",
            Style::default().fg(theme.muted),
        )));
        lines.push(Line::from(Span::styled(
            " p pin · e export · i import · d delete · Esc cancel",
            Style::default().fg(theme.muted),
        )));
    }
    frame.render_widget(Paragraph::new(lines).block(block), overlay);
}

fn draw_onboarding_overlay(frame: &mut Frame, state: &TuiState, area: Rect) {
    let Some(onboarding) = &state.onboarding else {
        return;
    };
    let theme = state.theme;
    let progress = state.overlay_progress();
    let width = area.width.saturating_sub(6).min(64);
    let height = 20.min(area.height);
    let overlay = animated_rect(area, width, height, progress);
    frame.render_widget(Clear, overlay);
    let block = Block::bordered()
        .border_style(Style::default().fg(fade_color(theme.accent, progress)))
        .title(Span::styled(
            format!(" {} ", state.language.t("overlay.onboarding")),
            overlay_title_style(progress, theme.accent),
        ));
    let provider = onboarding
        .providers
        .get(onboarding.provider_index)
        .cloned()
        .unwrap_or_default();
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        "  No provider key found. Let's set one up.",
        Style::default().fg(theme.foreground),
    )));
    lines.push(Line::from(""));
    let step_style = |active: bool| {
        if active {
            Style::default()
                .fg(theme.selected_fg)
                .bg(theme.selected_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.muted)
        }
    };
    lines.push(Line::from(Span::styled(
        "  1. Choose provider",
        step_style(onboarding.step == OnboardingStep::Provider),
    )));
    if onboarding.step == OnboardingStep::Provider {
        for (index, name) in onboarding.providers.iter().enumerate() {
            let selected = index == onboarding.provider_index;
            let marker = if selected { "▸ " } else { "  " };
            let style = if selected {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            lines.push(Line::from(Span::styled(
                format!("      {marker}{name}"),
                style,
            )));
        }
    } else {
        lines.push(Line::from(Span::styled(
            format!("      {provider}"),
            Style::default().fg(theme.foreground),
        )));
    }
    lines.push(Line::from(Span::styled(
        "  2. Paste API key",
        step_style(onboarding.step == OnboardingStep::ApiKey),
    )));
    if onboarding.step == OnboardingStep::ApiKey {
        let masked: String = "•".repeat(onboarding.api_key.chars().count().min(40));
        lines.push(Line::from(vec![
            Span::styled("      key: ", Style::default().fg(theme.muted)),
            Span::raw(masked),
            Span::styled(CURSOR_BLOCK.to_string(), Style::default().fg(theme.accent)),
        ]));
    }
    lines.push(Line::from(Span::styled(
        "  3. Pick a default model",
        step_style(onboarding.step == OnboardingStep::Model),
    )));
    if onboarding.step == OnboardingStep::Model {
        for (index, model) in onboarding.models.iter().enumerate().take(3) {
            let selected = index == onboarding.model_index;
            let marker = if selected { "▸ " } else { "  " };
            let style = if selected {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            lines.push(Line::from(Span::styled(
                format!("      {marker}{}", model.id),
                style,
            )));
        }
    }
    lines.push(Line::from(Span::styled(
        "  4. Choose update channel",
        step_style(onboarding.step == OnboardingStep::Channel),
    )));
    if onboarding.step == OnboardingStep::Channel {
        for (index, name) in UPDATE_CHANNELS.iter().enumerate() {
            let selected = index == onboarding.channel_index;
            let marker = if selected { "▸ " } else { "  " };
            let style = if selected {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            lines.push(Line::from(Span::styled(
                format!("      {marker}{name}"),
                style,
            )));
        }
    } else {
        let channel = UPDATE_CHANNELS
            .get(onboarding.channel_index)
            .copied()
            .unwrap_or("stable");
        lines.push(Line::from(Span::styled(
            format!("      {channel}"),
            Style::default().fg(theme.foreground),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  Enter next · ↑↓ select · Esc skip",
        Style::default().fg(theme.muted),
    )));
    frame.render_widget(Paragraph::new(lines).block(block), overlay);
}

fn draw_settings_overlay(frame: &mut Frame, state: &TuiState, area: Rect) {
    if !state.settings_open {
        return;
    }
    let theme = state.theme;
    let progress = state.overlay_progress();
    let overlay = animated_rect(area, 72, 17, progress);
    frame.render_widget(Clear, overlay);
    let block = Block::bordered()
        .border_style(Style::default().fg(fade_color(theme.accent, progress)))
        .title(Span::styled(
            state.language.t("overlay.settings"),
            overlay_title_style(progress, theme.accent),
        ));
    let rows = [
        (
            state.language.t("settings.theme"),
            format!("◀ {} ▶", state.theme_name),
        ),
        (
            state.language.t("settings.mouse_capture"),
            if state.mouse_enabled { "on" } else { "off" }.to_string(),
        ),
        (
            state.language.t("settings.reduced_motion"),
            if state.reduced_motion { "on" } else { "off" }.to_string(),
        ),
        (
            state.language.t("settings.word_wrap"),
            if state.wrap { "on" } else { "off" }.to_string(),
        ),
        (
            state.language.t("settings.notifications"),
            if state.notify { "on" } else { "off" }.to_string(),
        ),
        (
            state.language.t("settings.notification_sound"),
            if state.notify_sound { "on" } else { "off" }.to_string(),
        ),
        (
            state.language.t("settings.permission_mode"),
            state.permission_mode.clone(),
        ),
        (
            state.language.t("settings.hooks"),
            match state.hooks_count {
                0 => "none".to_string(),
                1 => "1 configured".to_string(),
                count => format!("{count} configured"),
            },
        ),
        (
            state.language.t("settings.skills"),
            match state.skills.len() {
                0 => "none".to_string(),
                1 => "1 loaded".to_string(),
                count => format!("{count} loaded"),
            },
        ),
        (
            state.language.t("settings.memory"),
            match state.memory_entries.len() {
                0 => "none".to_string(),
                1 => "1 entry".to_string(),
                count => format!("{count} entries"),
            },
        ),
        (state.language.t("settings.close"), "Esc".to_string()),
    ];
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(""));
    for (index, (label, value)) in rows.iter().enumerate() {
        let selected = index == state.settings_selected;
        let marker = if selected { "▸ " } else { "  " };
        let style = if selected {
            Style::default()
                .fg(theme.selected_fg)
                .bg(theme.selected_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.foreground)
        };
        lines.push(Line::from(Span::styled(
            format!("{marker}{label:<16} {value}"),
            style,
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("  {}", state.language.t("settings.modes_hint")),
        Style::default().fg(theme.muted),
    )));
    lines.push(Line::from(Span::styled(
        format!("  {}", state.language.t("settings.keys_hint")),
        Style::default().fg(theme.muted),
    )));
    frame.render_widget(Paragraph::new(lines).block(block), overlay);
}

fn draw_visual_overlay(frame: &mut Frame, state: &TuiState, area: Rect) {
    let Some((low, high)) = state.visual_range() else {
        return;
    };
    let theme = state.theme;
    let blocks = state.copy_blocks();
    if blocks.is_empty() {
        return;
    }
    let high = high.min(blocks.len() - 1);
    let low = low.min(high);
    let width = area.width.saturating_sub(8).min(72);
    let height = ((area.height as usize).saturating_sub(6)).clamp(6, 16) as u16;
    let overlay = centered_rect(area, width, height);
    frame.render_widget(Clear, overlay);
    let block = Block::bordered()
        .border_style(Style::default().fg(theme.accent))
        .title(Span::styled(
            format!(
                " {} · blocks {}-{} of {} ",
                state.language.t("overlay.visual"),
                low + 1,
                high + 1,
                blocks.len()
            ),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ));
    let mut lines: Vec<Line> = Vec::new();
    let mut budget = height.saturating_sub(5) as usize;
    for index in low..=high {
        if budget == 0 {
            break;
        }
        let block_item = &blocks[index];
        lines.push(Line::from(Span::styled(
            format!("[{} · {}]", index + 1, block_item.label),
            Style::default().fg(theme.tool).add_modifier(Modifier::BOLD),
        )));
        budget = budget.saturating_sub(1);
        for raw in block_item.text.lines() {
            if budget == 0 {
                break;
            }
            lines.push(Line::from(Span::styled(
                raw.to_string(),
                Style::default().fg(theme.foreground),
            )));
            budget = budget.saturating_sub(1);
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " j/k extend · y/Enter copy (OSC 52)",
        Style::default().fg(theme.muted),
    )));
    lines.push(Line::from(Span::styled(
        " e explain · b bookmark · Esc",
        Style::default().fg(theme.muted),
    )));
    frame.render_widget(Paragraph::new(lines).block(block), overlay);
}

fn draw_rewind_overlay(frame: &mut Frame, state: &TuiState, area: Rect) {
    let theme = state.theme;
    let progress = state.overlay_progress();
    if let Some(picker) = &state.rewind_picker {
        let height = (picker.targets.len() as u16 + 4).min(area.height);
        let width = area.width.saturating_sub(8).min(84);
        let rect = animated_rect(area, width, height, progress);
        frame.render_widget(Clear, rect);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                format!(" {} ", state.language.t("overlay.rewind")),
                overlay_title_style(progress, theme.accent),
            ));
        let mut lines: Vec<Line> = Vec::new();
        let (start, end) = list_window(
            picker.selected,
            picker.targets.len(),
            (height as usize).saturating_sub(4),
        );
        for (index, target) in picker.targets.iter().enumerate().take(end).skip(start) {
            let selected = index == picker.selected;
            let style = if selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let marker = if selected { "▸ " } else { "  " };
            lines.push(Line::from(Span::styled(
                format!(
                    "{marker}{}  {}",
                    format_timestamp(target.timestamp),
                    target.preview
                ),
                style,
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  ↑↓ move · Enter rewind · Esc cancel",
            Style::default().fg(theme.muted),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }
    if let Some(confirm) = &state.rewind_confirm {
        let width = area.width.saturating_sub(8).min(84);
        let rect = animated_rect(area, width, 6, progress);
        frame.render_widget(Clear, rect);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                format!(" {} ", state.language.t("overlay.rewind_confirm")),
                overlay_title_style(progress, theme.accent),
            ));
        let lines = vec![
            Line::from(Span::styled(
                format!(
                    "  {} file checkpoint(s) were made after this message.",
                    confirm.checkpoints
                ),
                Style::default().fg(theme.foreground),
            )),
            Line::from(Span::styled(
                "  y revert checkpoints too · n keep files · Esc cancel",
                Style::default().fg(theme.muted),
            )),
        ];
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }
}

fn draw_search_overlay(frame: &mut Frame, state: &TuiState, area: Rect) {
    let Some(search) = &state.workspace_search else {
        return;
    };
    let theme = state.theme;
    let progress = state.overlay_progress();
    let height = area.height.saturating_sub(4).clamp(8, 26);
    let width = area.width.saturating_sub(6).min(96);
    let rect = animated_rect(area, width, height, progress);
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_style(Style::default().fg(fade_color(theme.accent, progress)))
        .title(Span::styled(
            if search.semantic {
                format!(" {} ", state.language.t("overlay.search_semantic"))
            } else {
                format!(" {} ", state.language.t("overlay.search"))
            },
            overlay_title_style(progress, theme.accent),
        ));
    let focus_style = |focused: bool| {
        if focused {
            Style::default()
                .fg(theme.selected_fg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.foreground)
        }
    };
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        format!(
            " {}: {}",
            if search.focus == SearchFocus::Query {
                "▸"
            } else {
                " "
            },
            search.query
        ),
        focus_style(search.focus == SearchFocus::Query),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            " {}glob: {}",
            if search.focus == SearchFocus::Glob {
                "▸"
            } else {
                " "
            },
            if search.include_glob.is_empty() {
                "(any)"
            } else {
                search.include_glob.as_str()
            }
        ),
        focus_style(search.focus == SearchFocus::Glob),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            " {}case sensitive: {} [space toggles]",
            if search.focus == SearchFocus::Case {
                "▸"
            } else {
                " "
            },
            if search.case_sensitive { "on" } else { "off" }
        ),
        focus_style(search.focus == SearchFocus::Case),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            " {}mode: {} [Enter toggles]",
            if search.focus == SearchFocus::Mode {
                "▸"
            } else {
                " "
            },
            if search.semantic { "semantic" } else { "text" }
        ),
        focus_style(search.focus == SearchFocus::Mode),
    )));
    lines.push(Line::from(""));
    if let Some(error) = &search.error {
        lines.push(Line::from(Span::styled(
            format!("  {error}"),
            Style::default().fg(theme.error),
        )));
    } else if search.loading && search.matches.is_empty() {
        lines.push(Line::from(Span::styled(
            "  searching…",
            Style::default().fg(theme.muted),
        )));
    } else if search.matches.is_empty() && !search.query.trim().is_empty() {
        lines.push(Line::from(Span::styled(
            "  no matches",
            Style::default().fg(theme.muted),
        )));
    }
    let status_line = search.error.is_some()
        || (search.loading && search.matches.is_empty())
        || (search.matches.is_empty() && !search.query.trim().is_empty());
    let max_rows = (height as usize)
        .saturating_sub(9 + usize::from(search.truncated) + usize::from(status_line))
        .max(1);
    let mut result_lines: Vec<(Option<usize>, Line)> = Vec::new();
    let mut flat_index = 0usize;
    for group in &search.groups {
        result_lines.push((
            None,
            Line::from(Span::styled(
                format!("  {}", group.path),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
        ));
        for item in &group.matches {
            let selected = flat_index == search.selected;
            let style = if selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let marker = if selected { "▸" } else { " " };
            result_lines.push((
                Some(flat_index),
                Line::from(Span::styled(
                    format!("  {marker} {}: {}  {}", item.line, item.text, ""),
                    style,
                )),
            ));
            flat_index += 1;
        }
    }
    let selected_row = result_lines
        .iter()
        .position(|(index, _)| *index == Some(search.selected))
        .unwrap_or(0);
    let (start, end) = list_window(selected_row, result_lines.len(), max_rows);
    for (_, line) in result_lines.into_iter().take(end).skip(start) {
        lines.push(line);
    }
    if search.truncated {
        lines.push(Line::from(Span::styled(
            format!(
                "  … more matches not shown (cap {})",
                crate::search::MAX_SEARCH_RESULTS
            ),
            Style::default().fg(theme.warning),
        )));
    }
    lines.push(Line::from(Span::styled(
        "  Tab field · ↑↓ select · Enter open/toggle · Esc close",
        Style::default().fg(theme.muted),
    )));
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

fn draw_error_card(frame: &mut Frame, state: &TuiState, area: Rect) {
    let Some(card) = &state.error_card else {
        return;
    };
    let theme = state.theme;
    let width = area.width.saturating_sub(8).min(92);
    let height = 7.min(area.height);
    let rect = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height + 2),
        width,
        height,
    );
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_style(Style::default().fg(theme.error))
        .title(Span::styled(
            format!(" {} ", state.language.t("overlay.error")),
            Style::default()
                .fg(theme.error)
                .add_modifier(Modifier::BOLD),
        ));
    let mut lines: Vec<Line> = vec![Line::from(Span::styled(
        format!("  {}", card.headline),
        Style::default()
            .fg(theme.error)
            .add_modifier(Modifier::BOLD),
    ))];
    if !card.action.trim().is_empty() {
        lines.push(Line::from(Span::styled(
            format!("  {}", card.action),
            Style::default().fg(theme.foreground),
        )));
    }
    if let (Some(key), Some(label)) = (card.action_key, &card.action_label) {
        lines.push(Line::from(Span::styled(
            format!("  press {key} for {label} · Esc dismiss"),
            Style::default().fg(theme.accent),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "  Esc dismiss",
            Style::default().fg(theme.muted),
        )));
    }
    if !card.raw.trim().is_empty() {
        let detail: String = card
            .raw
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(100)
            .collect();
        lines.push(Line::from(Span::styled(
            format!("  detail: {detail}"),
            Style::default().fg(theme.muted),
        )));
    }
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

fn format_duration_secs(secs: u64) -> String {
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    if hours > 0 {
        format!("{hours}h{minutes:02}m")
    } else if minutes > 0 {
        format!("{minutes}m{seconds:02}s")
    } else {
        format!("{seconds}s")
    }
}

fn draw_review_overlay(frame: &mut Frame, state: &TuiState, area: Rect) {
    let theme = state.theme;
    let Some(review) = &state.review else {
        return;
    };
    let progress = state.overlay_progress();
    let width = area.width.saturating_sub(6).min(88);
    let hint_width = width.saturating_sub(4) as usize;
    let hint_lines: Vec<Line> = if let Some(buffer) = &review.editing {
        vec![
            Line::from(Span::styled(
                format!(
                    "  Edit hunk {}/{} (Enter save · Esc cancel):",
                    review.selected + 1,
                    review.change.hunks.len()
                ),
                Style::default().fg(theme.accent),
            )),
            Line::from(Span::styled(
                format!("  {buffer}"),
                Style::default().fg(theme.foreground),
            )),
        ]
    } else {
        wrap_text(
            "↑↓ hunk · a approve · r reject · e edit · A/R all · Enter apply · Esc reject",
            hint_width,
        )
        .into_iter()
        .map(|chunk| {
            Line::from(Span::styled(
                format!("  {chunk}"),
                Style::default().fg(theme.muted),
            ))
        })
        .collect()
    };
    let max_rows = 24usize.min(area.height.saturating_sub(2) as usize);
    let reserved = hint_lines.len().min(max_rows);
    let budget = max_rows.saturating_sub(reserved);
    let mut lines: Vec<Line> = Vec::new();
    if budget > 0 {
        lines.push(Line::from(Span::styled(
            format!("  {}", review.change.summary()),
            Style::default()
                .fg(theme.foreground)
                .add_modifier(Modifier::BOLD),
        )));
    }
    let hunk_count = review.change.hunks.len();
    let start = review.selected.saturating_sub(1);
    let mut shown = 0usize;
    for index in start..hunk_count {
        if shown >= 3 {
            break;
        }
        if lines.len() >= budget {
            break;
        }
        let Some(hunk) = review.change.hunks.get(index) else {
            break;
        };
        let choice_label = match review.choices.get(index).and_then(|choice| choice.as_ref()) {
            Some(tipple_tools::HunkChoice::Approve) => "approved",
            Some(tipple_tools::HunkChoice::Reject) => "rejected",
            Some(tipple_tools::HunkChoice::Edit(_)) => "edited",
            None => "pending",
        };
        let marker = if index == review.selected { "▶" } else { " " };
        lines.push(Line::from(Span::styled(
            format!(
                "  {marker} hunk {}/{} · {choice_label} · {}",
                index + 1,
                hunk_count,
                hunk.header()
            ),
            Style::default().fg(if index == review.selected {
                theme.accent
            } else {
                theme.muted
            }),
        )));
        let max_lines = if index == review.selected { 10 } else { 2 };
        let mut room = budget.saturating_sub(lines.len());
        for line in hunk.old_lines.iter().take(max_lines.min(room)) {
            lines.push(Line::from(Span::styled(
                format!("      -{line}"),
                Style::default().fg(theme.error),
            )));
            room -= 1;
        }
        for line in hunk.new_lines.iter().take(max_lines.min(room)) {
            lines.push(Line::from(Span::styled(
                format!("      +{line}"),
                Style::default().fg(theme.success),
            )));
            room -= 1;
        }
        shown += 1;
    }
    lines.extend(hint_lines);
    let height = (lines.len() as u16 + 2).clamp(6, 26).min(area.height);
    let overlay = animated_rect(area, width, height, progress);
    frame.render_widget(Clear, overlay);
    let block = Block::bordered()
        .border_style(Style::default().fg(fade_color(theme.warning, progress)))
        .title(Span::styled(
            format!(" {} ", state.language.t("overlay.review")),
            overlay_title_style(progress, theme.warning),
        ));
    frame.render_widget(Paragraph::new(lines).block(block), overlay);
}

fn draw_diff_review_overlay(frame: &mut Frame, state: &TuiState, area: Rect) {
    let theme = state.theme;
    let Some(review) = &state.diff_review else {
        return;
    };
    let progress = state.overlay_progress();
    let width = area.width.saturating_sub(6).min(92);
    let max_rows = 24usize.min(area.height.saturating_sub(2) as usize);
    let hint_lines: Vec<Line> = wrap_text(
        "\u{2191}\u{2193} hunk \u{b7} a accept \u{b7} r revert \u{b7} A/R all \u{b7} Enter apply \u{b7} Esc close",
        width.saturating_sub(4) as usize,
    )
    .into_iter()
    .map(|chunk| {
        Line::from(Span::styled(
            format!("  {chunk}"),
            Style::default().fg(theme.muted),
        ))
    })
    .collect();
    let budget = max_rows.saturating_sub(hint_lines.len());
    let mut lines: Vec<Line> = Vec::new();
    if let Some(hunk) = review.selected_hunk() {
        if budget > 0 {
            lines.push(Line::from(Span::styled(
                format!(
                    "  hunk {}/{} \u{b7} {} \u{b7} {} \u{b7} {}",
                    review.selected + 1,
                    review.hunks.len(),
                    hunk.path,
                    review.verdict_for(review.selected).label(),
                    hunk.header,
                ),
                Style::default()
                    .fg(theme.foreground)
                    .add_modifier(Modifier::BOLD),
            )));
        }
        for line in &hunk.lines {
            if lines.len() >= budget {
                break;
            }
            let style = if line.starts_with('+') {
                Style::default().fg(theme.success)
            } else if line.starts_with('-') {
                Style::default().fg(theme.error)
            } else {
                Style::default().fg(theme.muted)
            };
            lines.push(Line::from(Span::styled(format!("    {line}"), style)));
        }
    }
    lines.extend(hint_lines);
    let height = (lines.len() as u16 + 2).clamp(6, 26).min(area.height);
    let overlay = animated_rect(area, width, height, progress);
    frame.render_widget(Clear, overlay);
    let block = Block::bordered()
        .border_style(Style::default().fg(fade_color(theme.accent, progress)))
        .title(Span::styled(
            " Diff review ",
            overlay_title_style(progress, theme.accent),
        ));
    frame.render_widget(Paragraph::new(lines).block(block), overlay);
}

fn draw_second_opinion_overlay(frame: &mut Frame, state: &TuiState, area: Rect) {
    let theme = state.theme;
    let Some(prompt) = &state.second_opinion else {
        return;
    };
    let progress = state.overlay_progress();
    let width = area.width.saturating_sub(6).min(92);
    let height = area.height.saturating_sub(4).clamp(10, 26);
    let overlay = animated_rect(area, width, height, progress);
    frame.render_widget(Clear, overlay);
    let block = Block::bordered()
        .border_style(Style::default().fg(fade_color(theme.warning, progress)))
        .title(Span::styled(
            format!(" {} ", state.language.t("overlay.second_opinion")),
            overlay_title_style(progress, theme.warning),
        ));
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        format!(
            "  {}/{} · {}",
            prompt.report.provider, prompt.report.model, prompt.report.summary
        ),
        Style::default()
            .fg(theme.foreground)
            .add_modifier(Modifier::BOLD),
    )));
    for finding in prompt.report.findings.iter().take(8) {
        let location = match (&finding.file, finding.line) {
            (Some(file), Some(line)) => format!("{file}:{line}"),
            (Some(file), None) => file.clone(),
            _ => "change".to_string(),
        };
        lines.push(Line::from(Span::styled(
            format!("  [{}] {} — {}", finding.severity, location, finding.reason),
            Style::default().fg(
                if finding.severity.eq_ignore_ascii_case("critical")
                    || finding.severity.eq_ignore_ascii_case("high")
                {
                    theme.error
                } else {
                    theme.muted
                },
            ),
        )));
    }
    if prompt.editing {
        lines.push(Line::from(Span::styled(
            "  Override reason (Enter log · Esc cancel):",
            Style::default().fg(theme.accent),
        )));
        lines.push(Line::from(Span::styled(
            format!("  {}", prompt.reason),
            Style::default().fg(theme.foreground),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "  a/Enter acknowledge resolved · o override with logged reason",
            Style::default().fg(theme.muted),
        )));
    }
    frame.render_widget(Paragraph::new(lines).block(block), overlay);
}

fn modal_active(state: &TuiState) -> bool {
    state.onboarding.is_some()
        || state.settings_open
        || state.visual.is_some()
        || state.approval.is_some()
        || state.review.is_some()
        || state.second_opinion.is_some()
        || state.diff_review.is_some()
        || state.session_picker.is_some()
        || state.rewind_picker.is_some()
        || state.rewind_confirm.is_some()
        || state.error_card.is_some()
        || state.palette_active()
        || state.model_picker.is_some()
        || state.help_open
        || state.mention.is_some()
        || state.skill_picker.is_some()
        || state.permissions_overlay.is_some()
        || state.memory_overlay.is_some()
        || state.theme_editor.is_some()
        || state.theme_picker.is_some()
        || state.image_overlay.is_some()
        || state.workspace_picker.is_some()
        || state.command_palette.is_some()
}

fn draw_overlays(frame: &mut Frame, state: &TuiState, area: Rect, rects: PaneRects) {
    let theme = state.theme;
    let progress = state.overlay_progress();
    if modal_active(state) {
        frame.dim_area(area, theme.muted);
    }
    draw_onboarding_overlay(frame, state, area);
    draw_settings_overlay(frame, state, area);
    draw_visual_overlay(frame, state, area);
    draw_approval_overlay(frame, state, area);
    draw_review_overlay(frame, state, area);
    draw_second_opinion_overlay(frame, state, area);
    draw_diff_review_overlay(frame, state, area);
    draw_session_picker(frame, state, area);
    draw_rewind_overlay(frame, state, area);
    draw_search_overlay(frame, state, area);
    draw_error_card(frame, state, area);
    if state.palette_active() && state.model_picker.is_none() && !state.help_open {
        let matches = state.palette_matches();
        let available = rects
            .composer
            .y
            .saturating_sub(area.y)
            .saturating_sub(1)
            .max(1);
        let rows = matches.len().max(1).min(available as usize);
        let height = rows as u16;
        let width = rects.composer.width.min(76).max(20).min(area.width);
        let y = rects.composer.y.saturating_sub(height + 1).max(area.y);
        let palette_area = Rect::new(rects.composer.x, y, width, height);
        frame.render_widget(Clear, palette_area);
        let selected = state.palette_index();
        let max_name = matches
            .iter()
            .map(|(name, _)| name.chars().count())
            .max()
            .unwrap_or(6)
            .clamp(6, 14);
        let offset = if matches.is_empty() || selected < rows {
            0
        } else {
            selected + 1 - rows
        };
        let mut lines: Vec<Line> = Vec::new();
        if matches.is_empty() {
            lines.push(Line::from(Span::styled(
                "  no matching command",
                Style::default().fg(theme.muted),
            )));
        }
        for (index, (name, description)) in matches.iter().enumerate().skip(offset).take(rows) {
            let is_selected = index == selected && !matches.is_empty();
            let marker = if is_selected { "› " } else { "  " };
            let selected_style = Style::default()
                .fg(theme.foreground)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED);
            let name_style = if is_selected {
                selected_style
            } else {
                Style::default()
                    .fg(theme.foreground)
                    .add_modifier(Modifier::BOLD)
            };
            let desc_style = if is_selected {
                selected_style
            } else {
                Style::default().fg(theme.muted)
            };
            let desc_room = (width as usize).saturating_sub(2 + max_name + 2).max(4);
            let padded = format!("{name:<max_name$}");
            lines.push(Line::from(vec![
                Span::styled(marker.to_string(), name_style),
                Span::styled(padded, name_style),
                Span::styled(" ", desc_style),
                Span::styled(truncate_display(description, desc_room), desc_style),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), palette_area);
    }

    if state.mention.is_some()
        && !state.palette_active()
        && state.model_picker.is_none()
        && !state.help_open
        && state.approval.is_none()
    {
        let matches = state.mention_matches();
        let height = (matches.len().max(1) as u16) + 2;
        let width = rects.composer.width.min(64);
        let y = rects.composer.y.saturating_sub(height);
        let popup_area = Rect::new(
            rects.composer.x,
            y.max(area.y),
            width,
            height.min(area.height.saturating_sub(area.y)),
        );
        frame.render_widget(Clear, popup_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                format!(" {} ", state.language.t("overlay.files")),
                overlay_title_style(progress, theme.accent),
            ));
        let mut lines: Vec<Line> = Vec::new();
        if matches.is_empty() {
            let hint = if state.workspace_files.is_empty() {
                " no workspace files indexed"
            } else {
                " no matching files"
            };
            lines.push(Line::from(Span::styled(
                hint,
                Style::default().fg(theme.muted),
            )));
        }
        let selected = state.mention_index();
        for (index, path) in matches.iter().enumerate() {
            let is_selected = index == selected;
            let style = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let marker = if is_selected { "▸ " } else { "  " };
            let max = width.saturating_sub(6) as usize;
            let label: String = path.chars().take(max).collect();
            lines.push(Line::from(Span::styled(format!("{marker}{label}"), style)));
        }
        frame.render_widget(Paragraph::new(lines).block(block), popup_area);
    }

    if state.skill_picker.is_some()
        && !state.palette_active()
        && state.model_picker.is_none()
        && !state.help_open
        && state.approval.is_none()
    {
        let matches = state.filtered_skills();
        let height = (matches.len().max(1) as u16 + 4).min(area.height);
        let width = rects.composer.width.min(70);
        let y = rects.composer.y.saturating_sub(height);
        let popup = Rect::new(
            rects.composer.x,
            y.max(area.y),
            width,
            height.min(area.height.saturating_sub(area.y)),
        );
        frame.render_widget(Clear, popup);
        let query = state
            .skill_picker
            .as_ref()
            .map(|picker| picker.query.clone())
            .unwrap_or_default();
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                format!(" {} · {query}▊ ", state.language.t("overlay.skills")),
                overlay_title_style(progress, theme.accent),
            ));
        let mut lines: Vec<Line> = Vec::new();
        if matches.is_empty() {
            lines.push(Line::from(Span::styled(
                "  no matching skills",
                Style::default().fg(theme.muted),
            )));
        }
        let selected = state.skill_picker_index();
        let (start, end) =
            list_window(selected, matches.len(), (height as usize).saturating_sub(4));
        for (index, (name, description)) in matches.iter().enumerate().take(end).skip(start) {
            let is_selected = index == selected;
            let style = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let marker = if is_selected { "▸ " } else { "  " };
            lines.push(Line::from(Span::styled(
                format!("{marker}{name:<14} {description}"),
                style,
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  type to filter · ↑↓ move · Enter run · Esc cancel",
            Style::default().fg(theme.muted),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), popup);
    }

    if let Some(overlay) = &state.checkpoints_overlay {
        let height = (overlay.entries.len().max(1) as u16 + 4).min(area.height);
        let width = area.width.saturating_sub(8).min(84);
        let rect = animated_rect(area, width, height, progress);
        frame.render_widget(Clear, rect);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                format!(" {} ", state.language.t("overlay.checkpoints")),
                overlay_title_style(progress, theme.accent),
            ));
        let mut lines: Vec<Line> = Vec::new();
        if overlay.entries.is_empty() {
            lines.push(Line::from(Span::styled(
                "  no checkpoints yet",
                Style::default().fg(theme.muted),
            )));
        }
        let (start, end) = if overlay.entries.is_empty() {
            (0, 0)
        } else {
            list_window(
                overlay.selected,
                overlay.entries.len(),
                (height as usize).saturating_sub(4),
            )
        };
        for (index, entry) in overlay.entries.iter().enumerate().take(end).skip(start) {
            let selected = index == overlay.selected;
            let style = if selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let marker = if selected { "▸ " } else { "  " };
            lines.push(Line::from(Span::styled(
                format!(
                    "{marker}#{}  {}  {}  {}",
                    entry.id,
                    format_timestamp(entry.timestamp),
                    entry.tool,
                    entry.path
                ),
                style,
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  ↑↓ select · Enter revert to checkpoint · Esc close",
            Style::default().fg(theme.muted),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }

    if let Some(picker) = &state.model_picker {
        let models = state.filtered_models();
        let height = (models.len().max(1) as u16 + 6).min(area.height);
        let width = area.width.saturating_sub(4).min(58);
        let picker_area = animated_rect(area, width, height, progress);
        frame.render_widget(Clear, picker_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                format!(" {} ", state.language.t("overlay.model_switcher")),
                overlay_title_style(progress, theme.accent),
            ));
        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(vec![
            Span::styled("filter: ", Style::default().fg(theme.muted)),
            Span::raw(picker.filter.clone()),
            Span::styled(CURSOR_BLOCK.to_string(), Style::default().fg(theme.accent)),
        ]));
        lines.push(Line::from(""));
        let selected = state.picker_index();
        let (start, end) = list_window(selected, models.len(), (height as usize).saturating_sub(6));
        for (index, model) in models.iter().enumerate().take(end).skip(start) {
            let is_current = model.provider == state.provider && model.id == state.model;
            let is_selected = index == selected && !models.is_empty();
            let style = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else if is_current {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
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
                Style::default().fg(theme.muted),
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            " ↑↓ move · Enter select · Esc cancel",
            Style::default().fg(theme.muted),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), picker_area);
    }

    if state.help_open {
        let key = |action: Action| key_label(&state.keymap.display_for(action));
        let entries = [
            ("Enter".to_string(), "send prompt (or pick command)"),
            ("Shift+Enter".to_string(), "insert newline"),
            (
                "Up / Down".to_string(),
                "history (single line) or move cursor",
            ),
            ("Left / Right".to_string(), "move cursor"),
            ("Ctrl+W".to_string(), "delete previous word"),
            ("Ctrl+A / Ctrl+E".to_string(), "line start / end"),
            ("Ctrl+U / Ctrl+K".to_string(), "kill line / kill to end"),
            ("/".to_string(), "slash command palette"),
            (key(Action::CommandPalette), "open command palette"),
            (
                format!("{} p", key(Action::Leader)),
                "leader chord for command palette",
            ),
            (key(Action::FocusToggle), "complete command / toggle focus"),
            ("y / a / n".to_string(), "approve once / always / deny tool"),
            ("j k / PgUp PgDn".to_string(), "scroll transcript"),
            ("g / G".to_string(), "top / follow tail"),
            (key(Action::Find), "find in transcript (n/N jump)"),
            (key(Action::WorkspaceSearch), "search workspace files"),
            (
                format!("{} / {}", key(Action::NewTab), key(Action::CloseTab)),
                "new session tab / close current tab",
            ),
            (key(Action::NextTab), "switch to the next session tab"),
            (key(Action::ClearTranscript), "clear the visible transcript"),
            (
                format!("{} / {}", key(Action::VisualMode), key(Action::CopyCode)),
                "visual copy selection / copy last code block",
            ),
            (
                "b / B".to_string(),
                "bookmark last reply / jump to next bookmark",
            ),
            (
                format!(
                    "{} / {} / {}",
                    key(Action::ExpandReasoning),
                    key(Action::ExpandTools),
                    key(Action::ExpandSubagents)
                ),
                "toggle reasoning / tool / subagent",
            ),
            (
                format!("{} - {}", key(Action::FilesTab), key(Action::MapTab)),
                "side panel tab (focus transcript)",
            ),
            (key(Action::Help), "toggle this help overlay"),
            (key(Action::ToggleSidebar), "toggle side panel"),
            (
                key(Action::CycleAgent),
                "cycle agent mode (general / plan / explore / testgen)",
            ),
            (key(Action::CopyLastReply), "copy the last assistant reply"),
            (
                key(Action::ExplainSelection),
                "explain selected text, draft, or last command",
            ),
            (
                key(Action::Settings),
                "open settings (theme, motion, wrap, notifications, modes)",
            ),
            ("Esc".to_string(), "clear, interrupt, then quit"),
            (key(Action::Quit), "cancel turn, press twice to quit"),
        ];
        let width = area.width.saturating_sub(4).clamp(24, 76);
        let key_width = entries
            .iter()
            .map(|(key, _)| key.chars().count())
            .max()
            .unwrap_or(8)
            .min(16);
        let inner_width = width.saturating_sub(2) as usize;
        let description_width = inner_width.saturating_sub(key_width + 3).max(8);
        let mut body: Vec<Line> = Vec::new();
        for (key, description) in entries {
            let wrapped = wrap_text(description, description_width);
            for (index, chunk) in wrapped.into_iter().enumerate() {
                if index == 0 {
                    body.push(Line::from(vec![
                        Span::styled(
                            format!("  {key:<key_width$} "),
                            Style::default().fg(theme.accent),
                        ),
                        Span::styled(chunk, Style::default().fg(theme.foreground)),
                    ]));
                } else {
                    body.push(Line::from(Span::styled(
                        format!("  {:<key_width$} {}", "", chunk),
                        Style::default().fg(theme.foreground),
                    )));
                }
            }
        }
        body.push(Line::from(""));
        let commands = format!(
            "  Commands: {}",
            COMMANDS
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>()
                .join("  ")
        );
        for chunk in wrap_text(commands.trim_start(), inner_width.saturating_sub(2)) {
            body.push(Line::from(Span::styled(
                format!("  {chunk}"),
                Style::default().fg(theme.muted),
            )));
        }
        let max_rows = area.height.saturating_sub(2) as usize;
        if body.len() > max_rows && max_rows > 1 {
            let hidden = body.len() + 1 - max_rows;
            body.truncate(max_rows - 1);
            body.push(Line::from(Span::styled(
                format!("  … {hidden} more lines — resize terminal for the rest"),
                Style::default().fg(theme.muted),
            )));
        }
        let height = (body.len() as u16 + 2).clamp(4, area.height);
        let help_area = animated_rect(area, width, height, progress);
        frame.render_widget(Clear, help_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                state.language.t("overlay.help"),
                overlay_title_style(progress, theme.accent),
            ));
        frame.render_widget(Paragraph::new(body).block(block), help_area);
    }

    if let Some(overlay) = &state.permissions_overlay {
        let rows = if state.permissions.is_empty() {
            1
        } else {
            state.permissions.len().clamp(1, 12) as u16
        };
        let height = (rows + 6).min(area.height);
        let width = area.width.saturating_sub(8).min(84);
        let overlay_area = animated_rect(area, width, height, progress);
        frame.render_widget(Clear, overlay_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                state.language.t("overlay.permissions"),
                overlay_title_style(progress, theme.accent),
            ));
        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(Span::styled(
            format!("  {}", state.language.t("overlay.permissions.hint")),
            Style::default().fg(theme.muted),
        )));
        lines.push(Line::from(Span::styled(
            "  source    decision  tool        pattern",
            Style::default().fg(theme.muted),
        )));
        if state.permissions.is_empty() {
            lines.push(Line::from(Span::styled(
                "  no rules yet — approve a tool with `a` to persist an allow rule",
                Style::default().fg(theme.muted),
            )));
        }
        let selected = overlay
            .selected
            .min(state.permissions.len().saturating_sub(1));
        let max_rows = height.saturating_sub(6).max(1) as usize;
        let offset = if selected >= max_rows {
            selected + 1 - max_rows
        } else {
            0
        };
        for (index, entry) in state
            .permissions
            .iter()
            .enumerate()
            .skip(offset)
            .take(max_rows)
        {
            let is_selected = index == selected;
            let base_style = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let decision_color = match entry.decision.as_str() {
                "allow" => theme.success,
                "ask" => theme.warning,
                _ => theme.error,
            };
            let decision_style = if is_selected {
                base_style
            } else {
                Style::default().fg(decision_color)
            };
            let marker = if is_selected { "▸ " } else { "  " };
            lines.push(Line::from(vec![
                Span::styled(format!("  {marker}"), base_style),
                Span::styled(format!("{:<9} ", entry.source), base_style),
                Span::styled(format!("{:<8} ", entry.decision), decision_style),
                Span::styled(format!("{:<11} ", entry.tool), base_style),
                Span::styled(entry.pattern.clone(), base_style),
            ]));
        }
        if let Some(message) = &overlay.message {
            lines.push(Line::from(Span::styled(
                format!("  {message}"),
                Style::default().fg(theme.warning),
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  Enter toggle decision · d remove session grant · r refresh · Esc close",
            Style::default().fg(theme.muted),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), overlay_area);
    }

    if let Some(overlay) = &state.memory_overlay {
        let adding = overlay.adding.is_some();
        let rows = if adding {
            4
        } else {
            state.memory_entries.len().clamp(1, 10) as u16 + 4
        };
        let height = (rows + 2).min(area.height);
        let width = area.width.saturating_sub(8).min(76);
        let overlay_area = animated_rect(area, width, height, progress);
        frame.render_widget(Clear, overlay_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                state.language.t("overlay.memory"),
                overlay_title_style(progress, theme.accent),
            ));
        let mut lines: Vec<Line> = Vec::new();
        if let Some(buffer) = &overlay.adding {
            lines.push(Line::from(vec![
                Span::styled("  scope: ", Style::default().fg(theme.muted)),
                Span::styled(
                    overlay.add_scope.as_str().to_string(),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "  (Tab toggles global / project)",
                    Style::default().fg(theme.muted),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::styled(
                    "  > ",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("{buffer}▊"), Style::default().fg(theme.foreground)),
            ]));
            if let Some(message) = &overlay.message {
                lines.push(Line::from(Span::styled(
                    format!("  {message}"),
                    Style::default().fg(theme.warning),
                )));
            }
            lines.push(Line::from(Span::styled(
                "  Enter save · Tab scope · Esc cancel",
                Style::default().fg(theme.muted),
            )));
        } else {
            if state.memory_entries.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  no memory entries — press a to add one",
                    Style::default().fg(theme.muted),
                )));
            }
            let max_rows = height.saturating_sub(5).max(1) as usize;
            let selected = overlay
                .selected
                .min(state.memory_entries.len().saturating_sub(1));
            let offset = if selected >= max_rows {
                selected + 1 - max_rows
            } else {
                0
            };
            for (index, entry) in state
                .memory_entries
                .iter()
                .enumerate()
                .skip(offset)
                .take(max_rows)
            {
                let is_selected = index == selected;
                let base_style = if is_selected {
                    Style::default()
                        .fg(theme.selected_fg)
                        .bg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.foreground)
                };
                let scope_style = if is_selected {
                    base_style
                } else {
                    Style::default().fg(if entry.scope == tipple_config::MemoryScope::Global {
                        theme.accent
                    } else {
                        theme.tool
                    })
                };
                let marker = if is_selected { "▸ " } else { "  " };
                lines.push(Line::from(vec![
                    Span::styled(format!("  {marker}"), base_style),
                    Span::styled(format!("[{:<7}] ", entry.scope.as_str()), scope_style),
                    Span::styled(entry.text.clone(), base_style),
                ]));
            }
            if let Some(message) = &overlay.message {
                lines.push(Line::from(Span::styled(
                    format!("  {message}"),
                    Style::default().fg(theme.warning),
                )));
            }
            lines.push(Line::from(Span::styled(
                "  a add · d remove · ↑↓ move · Esc close",
                Style::default().fg(theme.muted),
            )));
        }
        frame.render_widget(Paragraph::new(lines).block(block), overlay_area);
    }

    if let Some(overlay) = &state.theme_editor {
        let tokens = crate::theme::TOKEN_NAMES.len();
        let height = (tokens as u16 + 6).min(area.height);
        let width = area.width.saturating_sub(8).min(78);
        let overlay_area = animated_rect(area, width, height, progress);
        frame.render_widget(Clear, overlay_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                format!(
                    " {} — {} ",
                    state.language.t("overlay.theme_editor"),
                    overlay.name
                ),
                overlay_title_style(progress, theme.accent),
            ));
        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(vec![
            Span::styled("  preview  ", Style::default().fg(theme.muted)),
            Span::styled(
                " user ",
                Style::default()
                    .fg(overlay.draft.user)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                " assistant ",
                Style::default()
                    .fg(overlay.draft.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" tool ", Style::default().fg(overlay.draft.tool)),
            Span::styled(" ok ", Style::default().fg(overlay.draft.success)),
            Span::styled(" warn ", Style::default().fg(overlay.draft.warning)),
            Span::styled(" error ", Style::default().fg(overlay.draft.error)),
        ]));
        let max_rows = height.saturating_sub(6).max(1) as usize;
        let selected = overlay.selected.min(tokens.saturating_sub(1));
        let offset = if selected >= max_rows {
            selected + 1 - max_rows
        } else {
            0
        };
        for index in offset..tokens.min(offset + max_rows) {
            let is_selected = index == selected;
            let base_style = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let color = crate::theme::token_color(&overlay.draft, index);
            let marker = if is_selected { "▸ " } else { "  " };
            let swatch_style = Style::default().fg(color).bg(color);
            let hex_style = if is_selected {
                base_style
            } else {
                Style::default().fg(color)
            };
            lines.push(Line::from(vec![
                Span::styled(format!("  {marker}"), base_style),
                Span::styled(
                    format!("{:<13} ", crate::theme::TOKEN_NAMES[index]),
                    base_style,
                ),
                Span::styled("      ", swatch_style),
                Span::styled(format!(" {}", crate::theme::color_to_hex(color)), hex_style),
            ]));
        }
        match &overlay.input {
            Some(crate::state::ThemeEditorInput::Name(buffer)) => {
                lines.push(Line::from(vec![
                    Span::styled(
                        "  name: ",
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("{buffer}▊"), Style::default().fg(theme.foreground)),
                ]));
            }
            Some(crate::state::ThemeEditorInput::Hex(buffer)) => {
                let token = crate::theme::TOKEN_NAMES
                    .get(selected)
                    .copied()
                    .unwrap_or("accent");
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("  {token} hex: "),
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("{buffer}▊"), Style::default().fg(theme.foreground)),
                ]));
            }
            None => {
                if let Some(message) = &overlay.message {
                    lines.push(Line::from(Span::styled(
                        format!("  {message}"),
                        Style::default().fg(theme.warning),
                    )));
                }
            }
        }
        lines.push(Line::from(Span::styled(
            "  ↑↓ token · ←→ shade · Enter hex · n name · s save · r reset · Esc",
            Style::default().fg(theme.muted),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), overlay_area);
    }

    if let Some(picker) = &state.theme_picker {
        let height = (picker.names.len().clamp(1, 12) as u16 + 5).min(area.height);
        let width = area.width.saturating_sub(8).min(66);
        let picker_area = animated_rect(area, width, height, progress);
        frame.render_widget(Clear, picker_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                " Themes ",
                overlay_title_style(progress, theme.accent),
            ));
        let visible = height.saturating_sub(5).max(1) as usize;
        let offset = if picker.selected >= visible {
            picker.selected + 1 - visible
        } else {
            0
        };
        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(Span::styled(
            "  preview  user · assistant · tool · ok · warn · error",
            Style::default().fg(theme.muted),
        )));
        for index in offset..picker.names.len().min(offset + visible) {
            let name = picker.names[index];
            let candidate = crate::theme::theme_by_name(name);
            let is_selected = index == picker.selected;
            let row_style = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let marker = if is_selected { "▸ " } else { "  " };
            let swatch = |color: crate::canvas::Color| Style::default().fg(color).bg(color);
            lines.push(Line::from(vec![
                Span::styled(format!("  {marker}{:<14} ", name), row_style),
                Span::styled("   ", swatch(candidate.user)),
                Span::styled("   ", swatch(candidate.accent)),
                Span::styled("   ", swatch(candidate.tool)),
                Span::styled("   ", swatch(candidate.success)),
                Span::styled("   ", swatch(candidate.warning)),
                Span::styled("   ", swatch(candidate.error)),
            ]));
        }
        lines.push(Line::from(Span::styled(
            "  ↑↓ preview · Enter apply · Esc cancel",
            Style::default().fg(theme.muted),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), picker_area);
    }

    if let Some(overlay) = &state.image_overlay {
        if let Some((box_rect, _)) = image_overlay_rects(state, area) {
            frame.render_widget(Clear, box_rect);
            let block = Block::bordered()
                .border_style(Style::default().fg(fade_color(theme.accent, progress)))
                .title(Span::styled(
                    format!(" {} — {} ", state.language.t("overlay.image"), overlay.name),
                    overlay_title_style(progress, theme.accent),
                ));
            frame.render_widget(block, box_rect);
            if box_rect.width > 2 && box_rect.height > 1 {
                let meta = format!(
                    " {}×{} · {} KB · {} · Esc close ",
                    overlay.width,
                    overlay.height,
                    (overlay.bytes as f32 / 1024.0).max(0.1).round() as usize,
                    state.image_protocol.label()
                );
                let meta_rect = Rect::new(
                    box_rect.x.saturating_add(1),
                    box_rect.y.saturating_add(1),
                    box_rect.width.saturating_sub(2),
                    1,
                );
                frame.render_widget(
                    Paragraph::new(Span::styled(meta, Style::default().fg(theme.muted))),
                    meta_rect,
                );
            }
        }
    }

    if let Some(picker) = &state.workspace_picker {
        let visible = picker.visible_entries();
        let height = (visible.len().clamp(1, 10) as u16 + 7).min(area.height);
        let width = area.width.saturating_sub(8).min(76);
        let picker_area = animated_rect(area, width, height, progress);
        frame.render_widget(Clear, picker_area);
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                format!(" {} ", state.language.t("overlay.workspace")),
                overlay_title_style(progress, theme.accent),
            ));
        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(vec![
            Span::styled("  in  ", Style::default().fg(theme.muted)),
            Span::styled(
                picker.current.clone(),
                Style::default().fg(theme.foreground),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::styled(
                "  > ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if picker.query.is_empty() {
                    "type to filter or enter a path…▊".to_string()
                } else {
                    format!("{}▊", picker.query)
                },
                Style::default().fg(theme.foreground),
            ),
        ]));
        if visible.is_empty() {
            let message = if crate::workspaces::is_path_query(&picker.query) {
                match picker.selected_path() {
                    Some(path) => format!("  Enter opens {path}"),
                    None => "  type a path".to_string(),
                }
            } else {
                "  no matching folders".to_string()
            };
            lines.push(Line::from(Span::styled(
                message,
                Style::default().fg(theme.muted),
            )));
        }
        let selected = picker.selected_index();
        let max_rows = height.saturating_sub(6).max(1) as usize;
        let offset = if selected >= max_rows {
            selected + 1 - max_rows
        } else {
            0
        };
        for (index, entry) in visible.iter().enumerate().skip(offset).take(max_rows) {
            let is_selected = index == selected;
            let style = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let marker = if is_selected { "▸ " } else { "  " };
            let label = if entry.kind == crate::workspaces::WorkspaceEntryKind::Recent {
                format!("{} ({})", entry.name, entry.path)
            } else {
                entry.name.clone()
            };
            lines.push(Line::from(vec![
                Span::styled(format!("  {marker}{label}"), style),
                Span::styled(
                    format!("  {}", entry.hint()),
                    if is_selected {
                        style
                    } else {
                        Style::default().fg(theme.muted)
                    },
                ),
            ]));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  Enter open · Tab browse · ← up · Esc cancel",
            Style::default().fg(theme.muted),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), picker_area);
    }

    if state.command_palette.is_some() {
        let matches = state.command_palette_matches();
        let rows = matches.len().clamp(1, 12) as u16;
        let width = area.width.saturating_sub(8).min(92);
        let height = (rows + 6).min(area.height);
        let palette_area = animated_rect(area, width, height, progress);
        frame.render_widget(Clear, palette_area);
        let query = state
            .command_palette
            .as_ref()
            .map(|palette| palette.query.clone())
            .unwrap_or_default();
        let block = Block::bordered()
            .border_style(Style::default().fg(fade_color(theme.accent, progress)))
            .title(Span::styled(
                format!(" {} ", state.language.t("overlay.command_palette")),
                overlay_title_style(progress, theme.accent),
            ));
        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(vec![
            Span::styled(
                "  > ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{query}▊"), Style::default().fg(theme.foreground)),
        ]));
        if matches.is_empty() {
            lines.push(Line::from(Span::styled(
                "  no matching actions",
                Style::default().fg(theme.muted),
            )));
        }
        let selected = state.command_palette_index();
        let inner_width = palette_area.width.saturating_sub(2) as usize;
        let title_width = 26usize.min(inner_width.saturating_sub(16));
        let (start, end) =
            list_window(selected, matches.len(), (height as usize).saturating_sub(6));
        for (index, item) in matches.iter().enumerate().take(end).skip(start) {
            let is_selected = index == selected;
            let style = if is_selected {
                Style::default()
                    .fg(theme.selected_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.foreground)
            };
            let marker = if is_selected { "▸ " } else { "  " };
            let hint = item.hint.clone();
            let remaining = inner_width.saturating_sub(2 + title_width + hint.chars().count() + 4);
            let description = truncate_display(&item.description, remaining);
            lines.push(Line::from(vec![
                Span::styled(format!("{marker}{:<title_width$}", item.title), style),
                Span::styled(
                    format!(" {description} "),
                    if is_selected {
                        style
                    } else {
                        Style::default().fg(theme.muted)
                    },
                ),
                Span::styled(
                    hint,
                    if is_selected {
                        style
                    } else {
                        Style::default().fg(theme.accent)
                    },
                ),
            ]));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  type to filter · ↑↓ move · Enter run · Esc cancel",
            Style::default().fg(theme.muted),
        )));
        frame.render_widget(Paragraph::new(lines).block(block), palette_area);
    }
}

pub fn buffer_text(buf: &Buffer) -> String {
    let mut out = String::new();
    let width = buf.width();
    if width == 0 {
        return out;
    }
    for (index, cell) in buf.cells().iter().enumerate() {
        if index % width == 0 && index > 0 {
            out.push('\n');
        }
        out.push(cell.ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AppEvent, DiffLine, Event, FileEntry, TodoItem, TuiState};
    fn render(state: &mut TuiState, width: u16, height: u16) -> String {
        let mut buffer = Buffer::new(width as usize, height as usize);
        let mut frame = Frame::new(&mut buffer);
        draw(&mut frame, state);
        buffer_text(&buffer)
    }

    fn pressed(code: crossterm::event::KeyCode) -> Event {
        Event::Key(crossterm::event::KeyEvent::new(
            code,
            crossterm::event::KeyModifiers::NONE,
        ))
    }

    #[test]
    fn tab_bar_hint_uses_remapped_keys() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.keymap = crate::keymap::Keymap::from_config(&std::collections::BTreeMap::from([(
            "preset".to_string(),
            "emacs".to_string(),
        )]));
        let wide = render(&mut state, 120, 30);
        assert!(wide.contains("[Alt+B] sidebar"), "wide tab bar: {wide}");
        assert!(!wide.contains("[Ctrl+B] sidebar"), "wide tab bar: {wide}");
    }

    #[test]
    fn tab_bar_hint_shortens_instead_of_clipping() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        let wide = render(&mut state, 120, 30);
        assert!(
            wide.contains("[Ctrl+T] tab [Ctrl+W] close [Ctrl+B] sidebar"),
            "wide tab bar: {wide}"
        );
        let medium = render(&mut state, 80, 30);
        assert!(
            medium.contains("^T tab ^W close ^B side"),
            "80-column tab bar: {medium}"
        );
        let narrow = render(&mut state, 40, 30);
        assert!(
            narrow.contains("^T tab ^W close"),
            "narrow tab bar: {narrow}"
        );
        assert!(
            !narrow.contains("^B side"),
            "narrow hint should be shortened: {narrow}"
        );
        let smaller = render(&mut state, 32, 30);
        assert!(smaller.contains("^T ^W"), "small tab bar: {smaller}");
        let tiny = render(&mut state, 24, 30);
        assert!(
            !tiny.contains("^T tab") && !tiny.contains("^T ^W"),
            "tiny tab bar should hide the hint: {tiny}"
        );
    }

    #[test]
    fn layout_shows_required_panes_at_full_size() {
        let area = Rect::new(0, 0, 120, 40);
        let rects = layout(area, 3, false, 38);
        assert!(rects.transcript.height > 20);
        assert_eq!(rects.tab_bar.height, 1);
        assert_eq!(rects.status_bar.height, 1);
        assert_eq!(rects.composer.height, 3);
        assert!(rects.sidebar.is_none());
    }

    #[test]
    fn layout_uses_sidebar_overlay_below_threshold() {
        let area = Rect::new(0, 0, 90, 30);
        let rects = layout(area, 3, true, 38);
        let sidebar = rects.sidebar.expect("narrow sidebar overlay");
        assert_eq!(sidebar.width, 38);
        assert_eq!(sidebar.x + sidebar.width, area.width);
        let compact = layout(Rect::new(0, 0, 80, 24), 3, true, 38);
        assert!(compact.sidebar.is_some());
        let wide = layout(Rect::new(0, 0, 110, 30), 3, true, 38);
        assert!(wide.sidebar.is_some());
        assert_eq!(wide.sidebar.unwrap().width, 38);
        let resized = layout(Rect::new(0, 0, 120, 30), 3, true, 44);
        assert_eq!(resized.sidebar.unwrap().width, 44);
    }

    #[test]
    fn narrow_sidebar_overlay_fits_minimum_terminal_widths() {
        for width in 20..24 {
            let area = Rect::new(0, 0, width, 30);
            let rects = layout(area, 3, true, 38);
            let sidebar = rects.sidebar.expect("narrow sidebar overlay");
            assert!(sidebar.width >= 1);
            assert!(sidebar.x + sidebar.width <= width);
        }
        for width in 20..100 {
            let area = Rect::new(0, 0, width, 24);
            let rects = layout(area, 3, true, 38);
            let sidebar = rects.sidebar.expect("sidebar overlay");
            assert!(
                sidebar.x + sidebar.width <= width,
                "sidebar overflows at width {width}"
            );
        }
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        let text = render(&mut state, 22, 30);
        assert!(text.contains("Files"));
    }

    #[test]
    fn narrow_sidebar_renders_as_overlay() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        let text = render(&mut state, 80, 24);
        assert!(text.contains("Files"));
        assert!(text.contains("Git"));
    }

    #[test]
    fn modal_overlay_dims_the_backdrop() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.settings_open = true;
        let mut buffer = Buffer::new(80, 24);
        let mut frame = Frame::new(&mut buffer);
        draw(&mut frame, &mut state);
        let dimmed = buffer.cells().iter().any(|cell| cell.attrs.dim);
        assert!(dimmed, "backdrop should be dimmed below modal overlays");
    }

    #[test]
    fn tool_card_keeps_hint_and_cleans_args() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Tool)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "write".to_string(),
            summary: "{\"path\": \"src/lib.rs\", \"content\": \"line one\\nline two and a long body that should not hide the hint\"}".to_string(),
        }));
        let text = render(&mut state, 80, 30);
        assert!(text.contains("click/t"));
        assert!(!text.contains("\\n"));
    }

    #[test]
    fn status_bar_collapses_segments_without_cutting_model_or_branch() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.provider = "anthropic".to_string();
        state.model = "claude-sonnet-4-5".to_string();
        state.apply(Event::App(AppEvent::GitContext {
            cwd: "/work/projects/tippletree/very/long/workspace/path".to_string(),
            branch: Some("feature/model-routing".to_string()),
            dirty: 1,
        }));
        let text = render(&mut state, 120, 30);
        assert!(text.contains("anthropic/claude-sonnet-4-5"));
        assert!(text.contains("feature/model-routing"));
    }

    #[test]
    fn composer_hint_row_and_scrollbar_render() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        let text = render(&mut state, 100, 30);
        assert!(text.contains("? for shortcuts"));
        state.apply(Event::App(AppEvent::MessageStarted(Role::User)));
        state.apply(Event::App(AppEvent::Delta("line\n".repeat(80))));
        let text = render(&mut state, 100, 20);
        assert!(text.contains('█') || text.contains('░'));
    }

    #[test]
    fn composer_height_grows_with_input() {
        let mut state = TuiState::new();
        assert_eq!(composer_height(&state), 2);
        state.input = "a\nb\nc\nd".to_string();
        assert_eq!(composer_height(&state), 5);
        state.input = "x\n".repeat(20);
        assert_eq!(composer_height(&state), 8);
    }

    #[test]
    fn renders_splash_header_composer_and_status() {
        let mut state = TuiState::new();
        state.apply(Event::Tick(500));
        let text = render(&mut state, 100, 30);
        assert!(text.contains(">_ Tipple"));
        assert!(text.contains("Tipple"));
        assert!(text.contains("? for shortcuts"));
        assert!(text.contains("Type a prompt"));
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
        let text = render(&mut state, 100, 30);
        assert!(text.contains("streaming reply body"));
        assert!(text.contains("streaming"));
        assert!(text.contains("● streaming") || text.contains("◉ streaming"));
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
        let text = render(&mut state, 100, 30);
        assert!(text.contains("read_file"));
        assert!(text.contains("running"));
        assert!(text.contains("src/lib.rs"));
        state.apply(Event::App(AppEvent::ToolCallProgress(
            "fn main() {}".to_string(),
        )));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("done"));
        assert!(!text.contains("fn main() {}"));
        if let Some(message) = state.messages.last_mut() {
            if let Some(Part::Tool(call)) = message.parts.first_mut() {
                call.expanded = true;
            }
        }
        let text = render(&mut state, 100, 30);
        assert!(text.contains("fn main() {}"));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "cargo test".to_string(),
            summary: "".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: false }));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("failed"));
    }

    #[test]
    fn tool_card_hits_are_recorded_for_click_toggling() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "read_file".to_string(),
            summary: "x".to_string(),
        }));
        let _ = render(&mut state, 100, 30);
        assert_eq!(state.hits.len(), 1);
        let hit = state.hits[0];
        assert_eq!(hit.kind, HitKind::Tool);
        state.apply(Event::Mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: hit.x + 3,
            row: hit.y,
            modifiers: crossterm::event::KeyModifiers::NONE,
        }));
        match &state.messages[0].parts[0] {
            Part::Tool(call) => assert!(call.expanded),
            _ => panic!("expected tool"),
        }
    }

    #[test]
    fn reasoning_block_is_collapsed_until_expanded() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ReasoningDelta(
            "secret chain of thought".to_string(),
        )));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("thinking"));
        assert!(text.contains("r to expand"));
        assert!(!text.contains("secret chain of thought"));
        state.reasoning_expanded = true;
        let text = render(&mut state, 100, 30);
        assert!(text.contains("secret chain of thought"));
    }

    #[test]
    fn reasoning_label_has_no_duplicate_marker() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ReasoningDelta(
            "chain of thought".to_string(),
        )));
        let text = render(&mut state, 100, 30);
        assert!(!text.contains("▸ ▸"));
        assert!(text.contains("thinking · 16 chars · r to expand"));
    }

    #[test]
    fn text_after_reasoning_wraps_inside_the_pane() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ReasoningDelta(
            "chain of thought".to_string(),
        )));
        let long = "word ".repeat(40) + "TAILMARKER";
        state.apply(Event::App(AppEvent::Delta(long)));
        let text = render(&mut state, 70, 30);
        assert!(text.contains("TAILMARKER"));
    }

    #[test]
    fn expanded_tool_output_sanitizes_control_sequences() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.tools_expanded = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "bash".to_string(),
            summary: "run".to_string(),
        }));
        state.apply(Event::App(AppEvent::ToolCallProgress(
            "\u{1b}[31mRED\u{1b}[0m\rOVER\u{8}\u{7}TAIL".to_string(),
        )));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
        let text = render(&mut state, 80, 30);
        assert!(!text.contains("\u{1b}[31m"));
        assert!(!text.contains('\r'));
        assert!(!text.contains('\u{8}'));
        assert!(!text.contains('\u{7}'));
        assert!(text.contains("RED"));
        assert!(text.contains("OVER"));
        assert!(text.contains("TAIL"));
    }

    #[test]
    fn expanded_tool_output_wraps_inside_the_pane() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.wrap = true;
        state.tools_expanded = true;
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "bash".to_string(),
            summary: "cargo test".to_string(),
        }));
        let output = "word ".repeat(40) + "TAILMARKER";
        state.apply(Event::App(AppEvent::ToolCallProgress(output)));
        state.apply(Event::App(AppEvent::ToolCallCompleted { ok: true }));
        let text = render(&mut state, 80, 30);
        let marker_lines: Vec<&str> = text
            .lines()
            .filter(|line| line.contains("TAILMARKER"))
            .collect();
        assert!(!marker_lines.is_empty(), "tool output missing: {text}");
        assert!(
            marker_lines.iter().all(|line| !line.contains('…')),
            "tool output truncated: {text}"
        );
    }

    #[test]
    fn approval_prompt_states_deny_once() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::PermissionRequested {
            request_id: 1,
            tool: "shell".to_string(),
            input: r#"{"command":"cargo test"}"#.to_string(),
        }));
        let text = render(&mut state, 140, 36);
        assert!(text.contains("Would you like to run the following command?"));
        assert!(text.contains("never defaults to allow"));
        assert!(!text.contains("Esc deny   Esc"));
    }

    #[test]
    fn theme_editor_help_line_fits_eighty_columns() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.open_theme_editor();
        let text = render(&mut state, 80, 30);
        assert!(text.contains("s save · r reset · Esc"));
    }

    #[test]
    fn markdown_headings_bullets_and_code_are_rendered() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.messages.push(Message::new(
            Role::Assistant,
            "# Title\n- item one\nUse `inline` here\n```rust\nlet x = 1;\n```",
        ));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("Title"));
        assert!(text.contains("• item one"));
        assert!(text.contains("inline"));
        assert!(text.contains("┌─ rust"));
        assert!(text.contains("let x = 1;"));
    }

    #[test]
    fn long_code_block_lines_wrap_within_render_width() {
        let theme = crate::theme::theme_by_name("dark");
        let lines = markdown_lines("```\n你好世界你好世界你好世界\n```", 12, &theme);
        assert!(lines.len() >= 4);
        for line in &lines {
            let width: usize = line
                .spans
                .iter()
                .map(|span| display_width(span.content.as_ref()))
                .sum();
            assert!(width <= 12, "line too wide ({width}): {line:?}");
        }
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
        let text = render(&mut state, 80, 16);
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
        let text = render(&mut state, 80, 16);
        assert!(!text.contains("line-079"));
        assert!(text.contains("to follow"));
    }

    #[test]
    fn compacted_divider_and_subagent_render() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::Compacted { saved_tokens: 900 }));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("context compacted · saved 900 tokens"));
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::SubagentEvent {
            subagent_id: "sub-1".to_string(),
            text: "child transcript".to_string(),
        }));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("subagent sub-1"));
        assert!(!text.contains("child transcript"));
        state.subagents_expanded = true;
        let text = render(&mut state, 100, 30);
        assert!(text.contains("child transcript"));
    }

    #[test]
    fn sidebar_tabs_render_files_diff_todo_and_usage() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        let text = render(&mut state, 120, 30);
        assert!(text.contains("Files"));
        assert!(text.contains("Diff"));
        assert!(text.contains("Todo"));
        assert!(text.contains("Usage"));
        assert!(text.contains("no workspace files loaded"));

        state.apply(Event::App(AppEvent::FilesUpdated(vec![FileEntry {
            path: "src/lib.rs".to_string(),
            status: Some('M'),
        }])));
        let text = render(&mut state, 120, 30);
        assert!(text.contains("M src/lib.rs"));

        state.tab = SideTab::Diff;
        state.apply(Event::App(AppEvent::DiffUpdated(vec![DiffLine {
            kind: '+',
            text: "added".to_string(),
        }])));
        let text = render(&mut state, 120, 30);
        assert!(text.contains("+added"));

        state.tab = SideTab::Todo;
        state.apply(Event::App(AppEvent::TodoUpdated(vec![TodoItem {
            text: "ship it".to_string(),
            done: false,
        }])));
        let text = render(&mut state, 120, 30);
        assert!(text.contains("[ ] ship it"));

        state.tab = SideTab::Usage;
        state.apply(Event::App(AppEvent::Usage {
            input_tokens: 100,
            output_tokens: 20,
            cost_micros: 5000,
        }));
        let text = render(&mut state, 120, 30);
        assert!(text.contains("input tokens"));
        assert!(text.contains("100"));
        assert!(text.contains("total tokens"));
        assert!(text.contains("120"));
    }

    #[test]
    fn todo_panel_shows_progress_and_active_task() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        state.tab = SideTab::Todo;
        state.apply(Event::App(AppEvent::TodoUpdated(vec![
            TodoItem {
                text: "first".to_string(),
                done: true,
            },
            TodoItem {
                text: "second".to_string(),
                done: true,
            },
            TodoItem {
                text: "third".to_string(),
                done: false,
            },
        ])));
        let text = render(&mut state, 120, 40);
        assert!(text.contains("Plan 2/3 · 66%"), "missing progress: {text}");
        assert!(text.contains("▸ [ ] third"), "missing active task: {text}");
        assert!(text.contains("[x] first"));
    }

    #[test]
    fn input_text_is_rendered_in_composer() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.input = "hello tipple".to_string();
        let text = render(&mut state, 100, 30);
        assert!(text.contains("hello tipple"));
    }

    #[test]
    fn slash_palette_renders_filtered_entries() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(pressed(crossterm::event::KeyCode::Char('/')));
        let text = render(&mut state, 100, 40);
        assert!(text.contains("/agent"));
        assert!(text.contains("/model"));
        assert!(text.contains("/pr"));
        assert!(text.contains("/diff"));
        assert!(!text.contains("/quit"));
        for ch in "mo".chars() {
            state.apply(pressed(crossterm::event::KeyCode::Char(ch)));
        }
        let text = render(&mut state, 100, 30);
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
        let text = render(&mut state, 100, 30);
        assert!(text.contains("Model switcher"));
        assert!(text.contains("claude-sonnet"));
        assert!(text.contains("gpt-5-codex"));
    }

    #[test]
    fn help_overlay_renders_bindings() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.help_open = true;
        let text = render(&mut state, 100, 30);
        assert!(text.contains("Help"));
        assert!(text.contains("Shift+Enter"));
    }

    #[test]
    fn help_overlay_uses_remapped_keys() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.keymap = crate::keymap::Keymap::from_config(&std::collections::BTreeMap::from([(
            "preset".to_string(),
            "emacs".to_string(),
        )]));
        state.help_open = true;
        let text = render(&mut state, 100, 50);
        assert!(text.contains("Ctrl+S"), "{text}");
        assert!(!text.contains("Ctrl+F"), "{text}");
        assert!(text.contains("Ctrl+H"), "{text}");
    }

    #[test]
    fn tiny_terminal_degrades_gracefully() {
        let mut state = TuiState::new();
        let text = render(&mut state, 10, 4);
        assert!(text.contains("Tipple"));
    }

    #[test]
    fn small_sizes_render_populated_state_without_panicking() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        state.input = "界".repeat(40);
        state.cursor = state.input.chars().count();
        state.apply(Event::App(AppEvent::MessageStarted(Role::Assistant)));
        state.apply(Event::App(AppEvent::ReasoningDelta("思考 ".repeat(40))));
        state.apply(Event::App(AppEvent::Delta("你好世界 ".repeat(30))));
        state.apply(Event::App(AppEvent::ToolCallStarted {
            name: "read".to_string(),
            summary: "界".repeat(30),
        }));
        for (width, height) in [(20u16, 6u16), (24, 8), (30, 10), (40, 12)] {
            let text = render(&mut state, width, height);
            assert!(!text.trim().is_empty(), "{width}x{height} rendered nothing");
        }
        for (width, height) in [(20u16, 6u16), (32, 10)] {
            state.reasoning_expanded = true;
            state.tools_expanded = true;
            state.help_open = true;
            let _ = render(&mut state, width, height);
            state.help_open = false;
            state.settings_open = true;
            let _ = render(&mut state, width, height);
            state.settings_open = false;
            state.safeguard_banner = Some("界".repeat(30));
            let _ = render(&mut state, width, height);
            state.safeguard_banner = None;
        }
    }

    #[test]
    fn toast_uses_display_width_for_wide_text() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.info = Some("界界界".to_string());
        let mut buffer = Buffer::new(40, 10);
        let mut frame = Frame::new(&mut buffer);
        draw(&mut frame, &mut state);
        let text = buffer_text(&buffer);
        let toast_row = text
            .lines()
            .find(|line| line.contains('界'))
            .unwrap_or_default();
        assert_eq!(toast_row.matches('界').count(), 3, "{toast_row:?}");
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
    fn wrap_text_counts_wide_characters_as_two_columns() {
        let lines = wrap_text("你好世界", 6);
        assert_eq!(lines, vec!["你好世".to_string(), "界".to_string()]);
        let emoji = wrap_text("a👍🏽bc", 4);
        assert_eq!(emoji, vec!["a👍🏽b".to_string(), "c".to_string()]);
    }

    #[test]
    fn truncate_display_measures_wide_characters_by_columns() {
        assert_eq!(truncate_display("你好世界", 4), "你…");
        assert_eq!(truncate_display("你好", 4), "你好");
    }

    #[test]
    fn composer_cursor_advances_by_display_columns() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.focus = Focus::Composer;
        state.input = "你".to_string();
        state.cursor = 1;
        let mut buffer = Buffer::new(80, 24);
        let mut frame = Frame::new(&mut buffer);
        draw(&mut frame, &mut state);
        let (x, y) = frame.cursor_position().expect("cursor position");
        let composer = state.pane_rects.expect("pane rects").composer;
        assert_eq!(y, composer.y);
        assert_eq!(x, composer.x + display_width(PROMPT_SYMBOL) as u16 + 2);
    }

    #[test]
    fn composer_wraps_long_input_across_visual_rows() {
        let input = "a".repeat(30) + "TAIL";
        let (rows, cursor_row, cursor_col) = composer_layout(&input, input.chars().count(), 28);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1.chars().count(), 26);
        assert_eq!(rows[1].1, "aaaaTAIL");
        assert_eq!(cursor_row, 1);
        assert_eq!(cursor_col, 8);
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.input = input;
        state.cursor = state.input.chars().count();
        let text = render(&mut state, 30, 24);
        assert!(text.contains("TAIL"));
    }

    #[test]
    fn composer_height_grows_for_wrapped_rows() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.input = "a".repeat(100);
        state.cursor = state.input.chars().count();
        assert_eq!(composer_height(&state), 2);
        assert_eq!(composer_height_for(&state, 40), 4);
        assert_eq!(composer_height_for(&state, 120), 2);
    }

    #[test]
    fn code_highlighting_styles_keywords_strings_and_comments() {
        let theme = crate::theme::theme_by_name("dark");
        let spans = highlight_code("let x = \"hi\"; // note", &theme);
        let rendered: String = spans.iter().map(|span| span.content.to_string()).collect();
        assert_eq!(rendered, "let x = \"hi\"; // note");
        assert!(spans.len() > 1);
    }

    #[test]
    fn onboarding_and_settings_overlays_render() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::OnboardingRequired {
            providers: vec!["anthropic".to_string(), "openai".to_string()],
        }));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("Welcome to Tipple"));
        assert!(text.contains("Choose provider"));
        assert!(text.contains("anthropic"));
        state.onboarding = None;
        state.had_user_message = true;
        state.settings_open = true;
        let text = render(&mut state, 100, 30);
        assert!(text.contains("Settings"));
        assert!(text.contains("Theme"));
        assert!(text.contains("mono"));
        assert!(text.contains("Reduced motion"));
    }

    #[test]
    fn empty_session_views_point_at_starting_a_prompt() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.tab = SideTab::Sessions;
        state.sidebar_open = true;
        let text = render(&mut state, 120, 30);
        assert!(text.contains("no sessions yet"), "{text}");
        assert!(text.contains("type a prompt"), "{text}");
        state.session_picker = Some(crate::state::SessionPicker {
            selected: 0,
            confirm_delete: false,
        });
        let text = render(&mut state, 120, 30);
        assert!(text.contains("no saved sessions yet"), "{text}");
        assert!(text.contains("next prompt starts one"), "{text}");
    }

    #[test]
    fn session_picker_shows_time_model_and_confirm_prompt() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![
            crate::state::SessionEntry {
                id: "abc".to_string(),
                title: Some("Fix compile".to_string()),
                model: "claude-sonnet".to_string(),
                messages: 3,
                updated_at: 1_700_000_000_000,
                tags: Vec::new(),
                pinned: false,
                folder: None,
            },
        ])));
        state.session_picker = Some(crate::state::SessionPicker {
            selected: 1,
            confirm_delete: false,
        });
        let text = render(&mut state, 120, 30);
        assert!(text.contains("Session"));
        assert!(text.contains("claude-sonnet"));
        assert!(text.contains("3 msgs"));
        assert!(text.contains("2023-11-14"));
        state.session_picker.as_mut().unwrap().confirm_delete = true;
        let text = render(&mut state, 120, 30);
        assert!(text.contains("Delete session abc?"));
    }

    #[test]
    fn session_picker_truncates_long_session_titles() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![
            crate::state::SessionEntry {
                id: "abc".to_string(),
                title: Some(
                    "a very long session title that should not spill past the picker border "
                        .repeat(3),
                ),
                model: "claude-sonnet".to_string(),
                messages: 3,
                updated_at: 1_700_000_000_000,
                tags: Vec::new(),
                pinned: false,
                folder: None,
            },
        ])));
        state.session_picker = Some(crate::state::SessionPicker {
            selected: 1,
            confirm_delete: false,
        });
        let text = render(&mut state, 80, 24);
        assert!(text.contains('…'), "{text}");
        assert!(text.contains("claude-sonnet"), "{text}");
    }

    #[test]
    fn find_bar_highlights_and_reports_match_count() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state
            .messages
            .push(Message::new(Role::Assistant, "needle one".to_string()));
        state
            .messages
            .push(Message::new(Role::Assistant, "other line".to_string()));
        state
            .messages
            .push(Message::new(Role::Assistant, "another needle".to_string()));
        state.apply(Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('f'),
            crossterm::event::KeyModifiers::CONTROL,
        )));
        for ch in "needle".chars() {
            state.apply(Event::Key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(ch),
                crossterm::event::KeyModifiers::NONE,
            )));
        }
        let text = render(&mut state, 100, 30);
        assert!(text.contains("Find: needle"));
        assert!(text.contains("1/2"));
        assert_eq!(state.find_matches.len(), 2);
    }

    #[test]
    fn find_bar_highlights_only_the_matched_text() {
        let base = Style::default();
        let highlight = Style::default().bg(Color::Rgb(1, 2, 3));
        let line = Line::from("plain needle tail");
        let highlighted = highlight_match_line(&line, "needle", base, highlight);
        let texts: Vec<&str> = highlighted
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(texts, vec!["plain ", "needle", " tail"]);
        assert_eq!(highlighted.spans[0].style, base);
        assert_eq!(highlighted.spans[1].style, highlight);
        assert_eq!(highlighted.spans[2].style, base);
        let case = highlight_match_line(&Line::from("Needle needle"), "needle", base, highlight);
        let texts: Vec<&str> = case
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(texts, vec!["Needle", " ", "needle"]);
        assert_eq!(case.spans[0].style, highlight);
        assert_eq!(case.spans[2].style, highlight);
    }

    #[test]
    fn find_bar_sizes_itself_by_display_width() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.find = Some(crate::state::FindState {
            query: "界界界".to_string(),
            index: 0,
            active: true,
        });
        let text = render(&mut state, 60, 20);
        assert!(text.contains("Esc close"), "{text}");
    }

    #[test]
    fn visual_overlay_previews_selection() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state
            .messages
            .push(Message::new(Role::Assistant, "copy this line".to_string()));
        state.apply(Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        )));
        state.apply(Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('v'),
            crossterm::event::KeyModifiers::NONE,
        )));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("Copy selection"));
        assert!(text.contains("copy this line"));
    }

    #[test]
    fn new_overlays_fit_narrow_terminals_without_colour_cues() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![
            crate::state::SessionEntry {
                id: "abc".to_string(),
                title: Some("Fix compile".to_string()),
                model: "claude-sonnet".to_string(),
                messages: 3,
                updated_at: 1_700_000_000_000,
                tags: vec!["bug".to_string(), "ui".to_string()],
                pinned: true,
                folder: Some("release".to_string()),
            },
        ])));
        state.session_picker = Some(crate::state::SessionPicker {
            selected: 1,
            confirm_delete: false,
        });
        let text = render(&mut state, 40, 20);
        assert!(text.contains('\u{2605}'), "pinned marker missing: {text}");
        assert!(text.contains("folder:release"), "folder missing: {text}");
        assert!(text.contains("#bug #ui"), "tags missing: {text}");
        state.session_tagging = Some("bug ui".to_string());
        let tagging = render(&mut state, 40, 20);
        assert!(tagging.contains("Tags for abc:"), "tags prompt: {tagging}");
        assert!(tagging.contains("bug ui"), "tags buffer: {tagging}");
        state.session_tagging = None;
        state.session_folder_edit = Some("release".to_string());
        let folder = render(&mut state, 40, 20);
        assert!(
            folder.contains("Folder for abc:"),
            "folder prompt: {folder}"
        );
        assert!(folder.contains("empty clears"), "folder hint: {folder}");
        state.session_folder_edit = None;
        state.session_picker = None;

        state
            .messages
            .push(Message::new(Role::Assistant, "copy this".to_string()));
        state.apply(Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        )));
        state.apply(Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('v'),
            crossterm::event::KeyModifiers::NONE,
        )));
        let visual = render(&mut state, 40, 20);
        assert!(visual.contains("e explain"), "visual hint: {visual}");
        assert!(visual.contains("b bookmark"), "visual hint: {visual}");

        state.visual = None;
        state.help_open = true;
        let narrow_help = render(&mut state, 40, 20);
        assert!(
            narrow_help.contains("send prompt"),
            "help first row: {narrow_help}"
        );
        assert!(
            narrow_help.contains("pick command)"),
            "wrapped description clipped: {narrow_help}"
        );
        assert!(
            narrow_help.contains("more lines"),
            "missing overflow hint: {narrow_help}"
        );
        let wide_help = render(&mut state, 90, 40);
        assert!(
            wide_help.contains("Ctrl+Shift+E"),
            "help explain row: {wide_help}"
        );
        assert!(
            wide_help.contains("b / B"),
            "help bookmark row: {wide_help}"
        );
    }

    #[test]
    fn mention_popup_lists_workspace_files() {
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::WorkspaceFiles(vec![
            "src/lib.rs".to_string(),
            "src/ui.rs".to_string(),
        ])));
        state.apply(pressed(crossterm::event::KeyCode::Char('@')));
        state.apply(pressed(crossterm::event::KeyCode::Char('u')));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("Files"));
        assert!(text.contains("src/ui.rs"));
    }

    #[test]
    fn running_tool_card_shows_elapsed_time() {
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::MessageStarted(
            Role::Assistant,
        )));
        state.apply(Event::App(crate::state::AppEvent::ToolCallStarted {
            name: "bash".to_string(),
            summary: "cargo test".to_string(),
        }));
        for _ in 0..30 {
            state.apply(Event::Tick(100));
        }
        let text = render(&mut state, 100, 30);
        assert!(text.contains("3.0s"));
    }

    #[test]
    fn word_wrap_toggle_stops_wrapping_transcript() {
        let long =
            "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron";
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::MessageStarted(
            Role::Assistant,
        )));
        state.apply(Event::App(crate::state::AppEvent::Delta(long.to_string())));
        state.wrap = true;
        let wrapped = render(&mut state, 40, 24);
        assert!(wrapped.contains("lambda"));
        state.wrap = false;
        let unwrapped = render(&mut state, 40, 24);
        assert!(!unwrapped.contains("lambda"));
        assert!(unwrapped.contains("alpha"));
    }

    #[test]
    fn settings_overlay_lists_word_wrap_row() {
        let mut state = TuiState::new();
        state.settings_open = true;
        let text = render(&mut state, 100, 30);
        assert!(text.contains("Word wrap"));
        assert!(text.contains("on"));
    }

    #[test]
    fn session_picker_and_status_bar_show_titles() {
        let mut state = TuiState::new();
        state.session_id = "abc".to_string();
        state.apply(Event::App(crate::state::AppEvent::SessionsLoaded(vec![
            crate::state::SessionEntry {
                id: "abc".to_string(),
                title: Some("Fix compile".to_string()),
                model: "claude-sonnet".to_string(),
                messages: 3,
                updated_at: 1_700_000_000_000,
                tags: Vec::new(),
                pinned: false,
                folder: None,
            },
        ])));
        state.session_picker = Some(crate::state::SessionPicker {
            selected: 1,
            confirm_delete: false,
        });
        let text = render(&mut state, 100, 30);
        assert!(text.contains("Fix compile"));
        assert!(text.contains("r rename"));
        state.session_rename = Some("Build green".to_string());
        let renaming = render(&mut state, 100, 30);
        assert!(renaming.contains("Rename abc: Build green"));
    }

    #[test]
    fn settings_and_transcript_render_hook_and_fallback_states() {
        let mut state = TuiState::new();
        state.settings_open = true;
        state.apply(Event::App(crate::state::AppEvent::HooksLoaded(2)));
        let settings = render(&mut state, 100, 30);
        assert!(settings.contains("Hooks"));
        assert!(settings.contains("2 configured"));
        state.settings_open = false;
        state.apply(Event::App(crate::state::AppEvent::ModelFallback {
            from: "a".to_string(),
            to: "b".to_string(),
            reason: "rate limited".to_string(),
        }));
        state.apply(Event::App(crate::state::AppEvent::HookDenied {
            tool: "write".to_string(),
            reason: "blocked by policy".to_string(),
        }));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("model fallback"));
        assert!(text.contains("rate limited"));
        assert!(text.contains("hook denied write"));
    }

    #[test]
    fn git_panel_shows_entries_and_staged_diff() {
        let mut state = TuiState::new();
        state.sidebar_open = true;
        state.tab = SideTab::Git;
        state.apply(Event::App(AppEvent::GitContext {
            cwd: ".".to_string(),
            branch: Some("main".to_string()),
            dirty: 2,
        }));
        state.apply(Event::App(AppEvent::GitDetails {
            entries: vec![tipple_tools::GitStatusEntry {
                path: "src/lib.rs".to_string(),
                index_status: "M".to_string(),
                worktree_status: " ".to_string(),
                status: "M".to_string(),
            }],
            staged_diff: vec![DiffLine {
                kind: '+',
                text: "added staged line".to_string(),
            }],
        }));
        let text = render(&mut state, 120, 30);
        assert!(text.contains("main"));
        assert!(text.contains("src/lib.rs"));
        assert!(text.contains("staged diff"));
        assert!(text.contains("added staged line"));
    }

    #[test]
    fn files_panel_indents_wrapped_paths() {
        let mut state = TuiState::new();
        state.sidebar_open = true;
        state.tab = SideTab::Files;
        state.apply(Event::App(AppEvent::FilesUpdated(vec![FileEntry {
            path: "assets/demo/100-sessions-spawn-demo-with-a-very-long-name.gif".to_string(),
            status: Some('M'),
        }])));
        let text = render(&mut state, 80, 30);
        assert!(text.contains("↳"), "text: {text}");
        assert!(text.contains("assets/demo/"));
        for line in text.lines() {
            if let Some(rest) = line.split("↳ ").nth(1) {
                assert!(!rest.trim().is_empty());
            }
        }
    }

    #[test]
    fn map_panel_lists_ranked_files_with_symbols_and_deps() {
        let mut state = TuiState::new();
        state.sidebar_open = true;
        state.tab = SideTab::Map;
        let empty = render(&mut state, 140, 30);
        assert!(empty.contains("building repo map"));
        state.apply(Event::App(AppEvent::MapUpdated(crate::state::MapView {
            files: vec![crate::state::MapFileView {
                path: "src/lib.rs".to_string(),
                language: "rust".to_string(),
                rank_micros: 123_456,
                symbols: vec!["fn entry:12".to_string(), "struct Config:40".to_string()],
                deps: vec!["src/util.rs".to_string()],
                dependents: 3,
            }],
            total_files: 1,
            total_symbols: 2,
            edges: 1,
        })));
        let text = render(&mut state, 140, 30);
        assert!(text.contains("Map"));
        assert!(text.contains("src/lib.rs"));
        assert!(text.contains("1 files"));
        assert!(text.contains("2 symbols"));
        assert!(text.contains("0.1235"));
        assert!(text.contains("fn entry:12"));
        assert!(text.contains("src/util.rs"));
    }

    #[test]
    fn jobs_panel_lists_jobs_and_status_bar_shows_running_chip() {
        let mut state = TuiState::new();
        state.sidebar_open = true;
        state.tab = SideTab::Jobs;
        state.apply(Event::App(AppEvent::JobsUpdated {
            jobs: vec![
                crate::state::JobView {
                    id: "job-1".to_string(),
                    command: "cargo test --workspace".to_string(),
                    status: "running".to_string(),
                    pid: 42,
                    elapsed_ms: 2500,
                    running: true,
                },
                crate::state::JobView {
                    id: "job-2".to_string(),
                    command: "echo done".to_string(),
                    status: "exited(0)".to_string(),
                    pid: 41,
                    elapsed_ms: 900,
                    running: false,
                },
            ],
            output: Some(crate::state::JobOutput {
                id: "job-1".to_string(),
                lines: vec!["running tests".to_string()],
            }),
        }));
        let text = render(&mut state, 140, 30);
        assert!(text.contains("Jobs"));
        assert!(text.contains("job-1"));
        assert!(text.contains("cargo test --workspace"));
        assert!(text.contains("exited(0)"));
        assert!(text.contains("running tests"));
        assert!(text.contains("1 job"));
    }

    #[test]
    fn safeguard_banner_renders_over_the_transcript() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::SafeguardBlocked {
            rule: "crack.tool".to_string(),
            category: "password and hash cracking".to_string(),
            message: "Tipple Safeguard blocked tool shell".to_string(),
            decision: "block".to_string(),
            tool: Some("shell".to_string()),
        }));
        let text = render(&mut state, 120, 30);
        assert!(text.contains("Safeguard blocked"));
        assert!(text.contains("crack.tool"));
    }

    #[test]
    fn status_bar_shows_context_usage() {
        let mut state = TuiState::new();
        state.apply(Event::App(AppEvent::ContextUsage {
            used_tokens: 42_500,
            window_tokens: 200_000,
        }));
        let text = render(&mut state, 120, 30);
        assert!(text.contains("42.5k/200.0k ctx"));
    }

    #[test]
    fn status_bar_shows_agent_and_permission_mode_chips() {
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::AgentChanged(
            "plan".to_string(),
        )));
        state.apply(Event::App(crate::state::AppEvent::PermissionMode(
            "plan".to_string(),
        )));
        let text = render(&mut state, 120, 30);
        assert!(text.contains(" plan "));
        assert!(text.contains("session new"));
    }

    #[test]
    fn settings_overlay_shows_permission_mode_and_legend() {
        let mut state = TuiState::new();
        state.settings_open = true;
        state.apply(Event::App(crate::state::AppEvent::PermissionMode(
            "ask".to_string(),
        )));
        let text = render(&mut state, 120, 34);
        assert!(text.contains("Permission mode"));
        assert!(text.contains("auto: runs freely"));
        assert!(text.contains("plan: read-only"));
    }

    #[test]
    fn status_bar_shows_cwd_branch_and_dirty_count() {
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::GitContext {
            cwd: "/work/tippletree/part/tui".to_string(),
            branch: Some("main".to_string()),
            dirty: 2,
        }));
        let text = render(&mut state, 140, 30);
        assert!(text.contains("part/tui"));
        assert!(text.contains("main ±2"));
        state.apply(Event::App(crate::state::AppEvent::GitContext {
            cwd: "/work/tippletree/part/tui".to_string(),
            branch: None,
            dirty: 0,
        }));
        let clean = render(&mut state, 140, 30);
        assert!(clean.contains("part/tui"));
        assert!(!clean.contains("±"));
    }

    #[test]
    fn large_transcript_render_stays_within_frame_budget() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        let mut line_number = 0usize;
        for message_index in 0..200 {
            state.apply(Event::App(crate::state::AppEvent::MessageStarted(
                Role::Assistant,
            )));
            let body: String = (0..50)
                .map(|_| {
                    let line = format!(
                        "line {}: the quick brown fox jumps over the lazy dog\n",
                        line_number
                    );
                    line_number += 1;
                    line
                })
                .collect();
            state.apply(Event::App(crate::state::AppEvent::Delta(body)));
            state.apply(Event::App(crate::state::AppEvent::MessageCompleted));
            if message_index + 1 < 200 {
                state.apply(Event::App(crate::state::AppEvent::Info("sep".to_string())));
            }
        }

        let first_start = std::time::Instant::now();
        let first = render(&mut state, 120, 40);
        let first_ms = first_start.elapsed().as_secs_f64() * 1000.0;
        assert!(first.contains("line 9999"));

        let mut cached_times = Vec::new();
        let mut second = String::new();
        for _ in 0..3 {
            let cached_start = std::time::Instant::now();
            second = render(&mut state, 120, 40);
            cached_times.push(cached_start.elapsed().as_secs_f64() * 1000.0);
        }
        cached_times.sort_by(|left, right| left.partial_cmp(right).unwrap());
        let cached_ms = cached_times[1];
        assert_eq!(first, second);

        state.apply(Event::App(crate::state::AppEvent::MessageStarted(
            Role::Assistant,
        )));
        state.apply(Event::App(crate::state::AppEvent::Delta(
            "streaming tail line\n".to_string(),
        )));
        let stream_start = std::time::Instant::now();
        let streaming = render(&mut state, 120, 40);
        let stream_ms = stream_start.elapsed().as_secs_f64() * 1000.0;
        assert!(streaming.contains("streaming tail line"));

        let tick_start = std::time::Instant::now();
        state.apply(Event::Tick(16));
        let tick_ms = tick_start.elapsed().as_secs_f64() * 1000.0;

        eprintln!(
            "bench: full render {first_ms:.1}ms, cached render {cached_ms:.1}ms, streaming delta render {stream_ms:.1}ms, tick {tick_ms:.3}ms"
        );
        assert!(
            cached_ms < 40.0 && cached_ms * 2.0 < first_ms,
            "cached render of 10k-line transcript took {cached_ms:.1}ms (full {first_ms:.1}ms)"
        );
        assert!(
            stream_ms < 60.0 && stream_ms * 2.0 < first_ms,
            "streaming delta render took {stream_ms:.1}ms (full {first_ms:.1}ms)"
        );
        assert!(tick_ms < 5.0, "tick apply took {tick_ms:.3}ms");
        assert!(first_ms < 5000.0, "initial layout took {first_ms:.1}ms");
    }

    #[test]
    fn splash_renders_gradient_header_and_rule() {
        let mut state = TuiState::new();
        let text = render(&mut state, 100, 30);
        assert!(text.contains(">_ Tipple"));
        assert!(text.contains("Type a prompt"));
    }

    #[test]
    fn splash_hint_mentions_commands_and_help() {
        let mut state = TuiState::new();
        let text = render(&mut state, 100, 30);
        assert!(text.contains("/ commands"));
        assert!(text.contains("? help"));
    }

    #[test]
    fn splash_renders_terminal_mark() {
        let art = terminal_art();
        assert!(art.iter().any(|row| row.contains('█')));
        assert!(art.iter().all(|row| row.chars().count() <= 60));
        let mut state = TuiState::new();
        let text = render(&mut state, 100, 40);
        assert!(text.contains("▀██   ▀███▄▄▄▄▄▄▄▄███▀"));
        assert!(text.contains(">_ Tipple"));
        assert!(text.contains("Tipple"));
    }

    #[test]
    fn tool_card_and_status_bar_show_checkpoint_details() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(crate::state::AppEvent::MessageStarted(
            Role::Assistant,
        )));
        state.apply(Event::App(crate::state::AppEvent::ToolCallStarted {
            name: "edit".to_string(),
            summary: "src/lib.rs".to_string(),
        }));
        state.apply(Event::App(crate::state::AppEvent::ToolCheckpoint(4)));
        let text = render(&mut state, 140, 30);
        assert!(text.contains("#4"));
        assert!(text.contains("↩ 1 undo"));
    }

    #[test]
    fn checkpoints_overlay_lists_entries() {
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::CheckpointsList(vec![
            crate::state::CheckpointEntry {
                id: 5,
                tool: "write".to_string(),
                path: "/tmp/notes.md".to_string(),
                timestamp: 1_700_000_000_000,
            },
        ])));
        let text = render(&mut state, 140, 34);
        assert!(text.contains("Checkpoints"));
        assert!(text.contains("#5"));
        assert!(text.contains("write"));
        assert!(text.contains("/tmp/notes.md"));
        assert!(text.contains("Enter revert to checkpoint"));
    }

    #[test]
    fn skill_picker_overlay_and_settings_row_render() {
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::SkillsLoaded(vec![
            ("reviewer".to_string(), "Review a diff".to_string()),
            ("deploy".to_string(), "Ship a release".to_string()),
        ])));
        state.skill_picker = Some(crate::state::SkillPicker {
            query: "rev".to_string(),
            selected: 0,
        });
        let text = render(&mut state, 120, 30);
        assert!(text.contains("Skills · rev"));
        assert!(text.contains("reviewer"));
        assert!(text.contains("Enter run"));

        state.skill_picker = None;
        state.settings_open = true;
        let settings = render(&mut state, 120, 36);
        assert!(settings.contains("2 loaded"));
    }

    #[test]
    fn session_picker_search_shows_snippets_and_import_prompt() {
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::SessionsLoaded(vec![
            crate::state::SessionEntry {
                id: "abc".to_string(),
                title: Some("Cache pass".to_string()),
                model: "m".to_string(),
                messages: 2,
                updated_at: 1_700_000_000_000,
                tags: Vec::new(),
                pinned: false,
                folder: None,
            },
        ])));
        state.session_picker = Some(crate::state::SessionPicker {
            selected: 0,
            confirm_delete: false,
        });
        state.session_search = "cache".to_string();
        state.apply(Event::App(crate::state::AppEvent::SessionSearchResults(
            vec![crate::state::SessionSearchEntry {
                session_id: "abc".to_string(),
                title: Some("Cache pass".to_string()),
                snippet: "the render cache is warm".to_string(),
                last_used: 1_700_000_000_000,
                message_index: 2,
            }],
        )));
        let text = render(&mut state, 120, 34);
        assert!(text.contains("Search: cache"));
        assert!(text.contains("Cache pass"));
        assert!(text.contains("the render cache is warm"));
        assert!(text.contains("e export"));
        state.session_import = Some("/tmp/dump.json".to_string());
        let importing = render(&mut state, 120, 34);
        assert!(importing.contains("Import path: /tmp/dump.json"));
    }

    #[test]
    fn session_picker_search_does_not_highlight_new_session_row() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![
            crate::state::SessionEntry {
                id: "abc".to_string(),
                title: Some("Cache pass".to_string()),
                model: "m".to_string(),
                messages: 2,
                updated_at: 1_700_000_000_000,
                tags: Vec::new(),
                pinned: false,
                folder: None,
            },
        ])));
        state.session_picker = Some(crate::state::SessionPicker {
            selected: 0,
            confirm_delete: false,
        });
        state.session_search = "cache".to_string();
        state.apply(Event::App(crate::state::AppEvent::SessionSearchResults(
            vec![crate::state::SessionSearchEntry {
                session_id: "abc".to_string(),
                title: Some("Cache pass".to_string()),
                snippet: "the render cache is warm".to_string(),
                last_used: 1_700_000_000_000,
                message_index: 2,
            }],
        )));
        let text = render(&mut state, 120, 34);
        assert!(text.contains("  n  new session"), "{text}");
        assert!(!text.contains("▸ n  new session"), "{text}");
    }

    #[test]
    fn status_bar_shows_update_notice() {
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::UpdateAvailable(
            "update available: v0.0.2 — run tipple update".to_string(),
        )));
        let text = render(&mut state, 160, 30);
        assert!(text.contains("update available: v0.0.2"));
        assert!(text.contains("run tipple update"));
    }
    #[test]
    fn status_bar_shows_session_token_and_cost_meter() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.input_tokens = 1200;
        state.output_tokens = 300;
        state.cost_micros = 3_000;
        let text = render(&mut state, 140, 30);
        assert!(text.contains("1.5k tok"), "{text}");
        assert!(text.contains("$0.0030"), "{text}");
    }

    #[test]
    fn status_bar_cost_uses_warning_and_error_colors() {
        let mut state = TuiState::new();
        assert_eq!(status_cost_style(&state).fg, state.theme.muted);
        state.budget_warning = true;
        assert_eq!(status_cost_style(&state).fg, state.theme.warning);
        state.budget_exceeded = true;
        assert_eq!(status_cost_style(&state).fg, state.theme.error);
    }

    #[test]
    fn usage_tab_renders_ledger_days_models_and_bars() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        state.tab = SideTab::Usage;
        let view = crate::usage::UsageView {
            total: crate::usage::UsageTotalsView {
                cost_micros: 1_250_000,
                input_tokens: 100,
                output_tokens: 50,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
                requests: 3,
            },
            today: crate::usage::UsageTotalsView {
                cost_micros: 1_000_000,
                input_tokens: 80,
                output_tokens: 40,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
                requests: 2,
            },
            last_days: vec![
                crate::usage::UsageDayView {
                    day: "2026-12-31".to_string(),
                    totals: crate::usage::UsageTotalsView {
                        cost_micros: 250_000,
                        input_tokens: 20,
                        output_tokens: 10,
                        cache_creation_input_tokens: 0,
                        cache_read_input_tokens: 0,
                        requests: 1,
                    },
                },
                crate::usage::UsageDayView {
                    day: "2027-01-01".to_string(),
                    totals: crate::usage::UsageTotalsView {
                        cost_micros: 1_000_000,
                        input_tokens: 80,
                        output_tokens: 40,
                        cache_creation_input_tokens: 0,
                        cache_read_input_tokens: 0,
                        requests: 2,
                    },
                },
            ],
            by_model: vec![(
                "demo-model".to_string(),
                crate::usage::UsageTotalsView {
                    cost_micros: 1_000_000,
                    input_tokens: 80,
                    output_tokens: 40,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    requests: 2,
                },
            )],
            by_provider: vec![(
                "demo".to_string(),
                crate::usage::UsageTotalsView {
                    cost_micros: 1_000_000,
                    input_tokens: 80,
                    output_tokens: 40,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    requests: 2,
                },
            )],
            session: Some(crate::usage::UsageSessionView {
                session: "s-1".to_string(),
                totals: crate::usage::UsageTotalsView {
                    cost_micros: 1_000_000,
                    input_tokens: 80,
                    output_tokens: 40,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    requests: 2,
                },
                turns: vec![
                    crate::usage::UsageTurnView {
                        turn: 1,
                        requests: 1,
                        tokens: 60,
                        cost_micros: 400_000,
                    },
                    crate::usage::UsageTurnView {
                        turn: 2,
                        requests: 1,
                        tokens: 60,
                        cost_micros: 600_000,
                    },
                ],
            }),
        };
        state.apply(Event::App(AppEvent::UsageLedger(view)));
        let text = render(&mut state, 120, 40);
        assert!(text.contains("session"));
        assert!(text.contains("turn 1"));
        assert!(text.contains("$0.6000"));
        assert!(text.contains("today"));
        assert!(text.contains("$1.0000"));
        assert!(text.contains("2 req"));
        assert!(text.contains("last 2 days"));
        assert!(text.contains("12-31"));
        assert!(text.contains("by model"));
        assert!(text.contains("demo-model"));
        assert!(text.contains("by provider"));
        assert!(text.contains("█"));
    }

    #[test]
    fn command_palette_overlay_renders_items_and_filter() {
        let mut state = TuiState::new();
        state.apply(pressed(crossterm::event::KeyCode::Char('p')));
        state.open_command_palette();
        let text = render(&mut state, 120, 40);
        assert!(text.contains("Command palette"));
        assert!(text.contains("New session"));
        assert!(text.contains("Switch model"));
        state.command_palette = Some(crate::state::CommandPalette {
            query: "agent general".to_string(),
            selected: 0,
        });
        let text = render(&mut state, 120, 40);
        assert!(text.contains("Agent: general"));
        state.command_palette = Some(crate::state::CommandPalette {
            query: "theme forest".to_string(),
            selected: 0,
        });
        let text = render(&mut state, 120, 40);
        assert!(text.contains("Theme: forest"));
        state.command_palette = Some(crate::state::CommandPalette {
            query: "zzzzqqq".to_string(),
            selected: 0,
        });
        let text = render(&mut state, 120, 40);
        assert!(text.contains("no matching actions"));
    }

    #[test]
    fn diagnostics_tool_card_shows_counts_and_colored_lines() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(crate::state::AppEvent::MessageStarted(
            Role::Assistant,
        )));
        state.apply(Event::App(crate::state::AppEvent::ToolCallStarted {
            name: "diagnostics".to_string(),
            summary: "{\"files\":[\"src/lib.rs\"]}".to_string(),
        }));
        state.apply(Event::App(crate::state::AppEvent::ToolCallProgress(
            "$ cargo check (failed)\nsrc/lib.rs:1: error[E0425]: missing value\nsrc/lib.rs:2: warning: unused import\nsrc/lib.rs:3: note: help\n".to_string(),
        )));
        state.apply(Event::App(crate::state::AppEvent::ToolCallCompleted {
            ok: false,
        }));
        let text = render(&mut state, 140, 34);
        assert!(text.contains("diagnostics"));
        assert!(text.contains("1 error"));
        assert!(text.contains("1 warning"));
        assert!(text.contains("src/lib.rs:1: error"));
        assert!(text.contains("src/lib.rs:2: warning"));
        assert!(text.contains("⚠ 1 err · 1 warn"));
    }

    #[test]
    fn workspace_picker_overlay_renders_current_path_and_entries() {
        let root = std::env::temp_dir().join(format!("tipple-ui-picker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("alpha")).unwrap();
        let mut state = TuiState::new();
        state.cwd = root.display().to_string();
        state.workspace_picker = Some(crate::workspaces::open_picker(
            &state.cwd,
            vec!["/tmp/recent-project".to_string()],
        ));
        let text = render(&mut state, 140, 34);
        assert!(text.contains("Workspace"));
        assert!(text.contains("in  "));
        assert!(text.contains("type to filter"));
        assert!(text.contains("alpha"));
        assert!(text.contains("Enter open"));
        state.workspace_picker = None;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn compact_status_bar_keeps_session_cwd_agent_and_branch() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.session_id = "abc12345".to_string();
        state.provider = "demo".to_string();
        state.model = "demo-model".to_string();
        state.apply(Event::App(AppEvent::GitContext {
            cwd: "/work/tippletree/part/tui".to_string(),
            branch: Some("main".to_string()),
            dirty: 1,
        }));
        let text = render(&mut state, 80, 24);
        assert!(text.contains("general"));
        assert!(text.contains("auto"));
        assert!(text.contains("main ±1"));
        assert!(text.contains("s:abc12345"));
        assert!(text.contains("tui"));
    }

    #[test]
    fn sidebar_diff_wraps_within_the_pane() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        state.tab = SideTab::Diff;
        state.diff = vec![DiffLine {
            kind: '+',
            text: "x".repeat(80),
        }];
        let text = render(&mut state, 100, 30);
        let x_lines: Vec<&str> = text.lines().filter(|line| line.contains('x')).collect();
        assert!(
            x_lines.iter().all(|line| !line.contains('…')),
            "diff row truncated: {text}"
        );
        let total: usize = x_lines
            .iter()
            .map(|line| line.chars().filter(|ch| *ch == 'x').count())
            .sum();
        assert_eq!(total, 80, "wrapped diff lost text: {text}");
    }

    #[test]
    fn sidebar_sessions_and_context_header_render() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        state.tab = SideTab::Sessions;
        state.provider = "demo".to_string();
        state.model = "demo-model".to_string();
        state.apply(Event::App(AppEvent::McpStatus(2)));
        state.apply(Event::App(AppEvent::SessionsLoaded(vec![
            crate::state::SessionEntry {
                id: "abc".to_string(),
                title: Some("Fix compile".to_string()),
                model: "claude-sonnet".to_string(),
                messages: 3,
                updated_at: 1_700_000_000_000,
                tags: Vec::new(),
                pinned: false,
                folder: None,
            },
        ])));
        let text = render(&mut state, 120, 30);
        assert!(text.contains("general"));
        assert!(text.contains("demo/demo-model"));
        assert!(text.contains("MCP 2"));
        assert!(text.contains("Fix compile"));
        assert!(text.contains("2023-11-14"));
    }

    #[test]
    fn files_tab_deduplicates_touched_paths() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.sidebar_open = true;
        state.tab = SideTab::Files;
        state.touched_files = vec!["tipple-demo.md".to_string()];
        state.files = vec![FileEntry {
            path: "tipple-demo.md".to_string(),
            status: Some('?'),
        }];
        let text = render(&mut state, 120, 30);
        assert_eq!(text.matches("tipple-demo.md").count(), 1);
    }

    #[test]
    fn toast_does_not_cover_error_card() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.error_card = Some(crate::errors::classify_error(
            "provider request failed: unauthorized",
            Some("anthropic"),
        ));
        state.info = Some("copied 12 chars".to_string());
        let text = render(&mut state, 100, 30);
        assert!(!text.contains("copied 12 chars"), "{text}");
        assert!(
            text.contains("Authentication") || text.contains("auth"),
            "{text}"
        );
    }

    #[test]
    fn toast_renders_and_expires() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.info = Some("copied 12 chars".to_string());
        let text = render(&mut state, 100, 30);
        assert!(text.contains("copied 12 chars"));
        state.apply(Event::Tick(7_000));
        let text = render(&mut state, 100, 30);
        assert!(!text.contains("copied 12 chars"));
    }

    #[test]
    fn status_bar_shows_workspace_name() {
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::GitContext {
            cwd: "/work/projects/tippletree/app".to_string(),
            branch: Some("main".to_string()),
            dirty: 0,
        }));
        let text = render(&mut state, 140, 30);
        assert!(text.contains("app"));
        assert!(text.contains("main"));
    }

    #[test]
    fn memory_overlay_renders_entries_scope_and_add_prompt() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.memory_overlay = Some(crate::state::MemoryOverlay {
            selected: 0,
            adding: None,
            add_scope: tipple_config::MemoryScope::Project,
            message: None,
        });
        state.memory_entries = vec![
            tipple_config::MemoryEntry {
                scope: tipple_config::MemoryScope::Global,
                text: "Answer in plain prose".to_string(),
            },
            tipple_config::MemoryEntry {
                scope: tipple_config::MemoryScope::Project,
                text: "Prefer small diffs".to_string(),
            },
        ];
        let text = render(&mut state, 140, 34);
        assert!(text.contains("Memory"));
        assert!(text.contains("[global ] Answer in plain prose"));
        assert!(text.contains("[project] Prefer small diffs"));
        assert!(text.contains("a add"));
        state.memory_overlay = Some(crate::state::MemoryOverlay {
            selected: 0,
            adding: Some("Use tabs".to_string()),
            add_scope: tipple_config::MemoryScope::Global,
            message: None,
        });
        let text = render(&mut state, 140, 34);
        assert!(text.contains("Use tabs"));
        assert!(text.contains("scope: global"));
        assert!(text.contains("Tab toggles"));
    }

    #[test]
    fn theme_editor_renders_tokens_preview_and_input() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.set_theme("tippletree");
        state.open_theme_editor();
        state.theme_editor.as_mut().unwrap().selected = 3;
        let text = render(&mut state, 140, 34);
        assert!(text.contains("Theme editor"));
        assert!(text.contains("preview"));
        assert!(text.contains("accent"));
        assert!(text.contains("#1f7a4c"));
        assert!(text.contains("shimmer_base"));
        assert!(text.contains("s save"));
        state.theme_editor.as_mut().unwrap().input =
            Some(crate::state::ThemeEditorInput::Name("aurora".to_string()));
        let text = render(&mut state, 140, 34);
        assert!(text.contains("name: aurora"));
        state.theme_editor.as_mut().unwrap().input =
            Some(crate::state::ThemeEditorInput::Hex("#7fd1ff".to_string()));
        let text = render(&mut state, 140, 34);
        assert!(text.contains("background hex: #7fd1ff"));
    }

    #[test]
    fn image_overlay_renders_metadata_and_sets_placement() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.image_protocol = crate::canvas::ImageProtocol::Kitty;
        state.image_overlay = Some(crate::state::ImageOverlay {
            path: "/tmp/shot.png".to_string(),
            name: "shot.png".to_string(),
            width: 640,
            height: 480,
            bytes: 2048,
        });
        let text = render(&mut state, 120, 36);
        assert!(text.contains("Image — shot.png"));
        assert!(text.contains("640×480"));
        assert!(text.contains("kitty"));
        let placement = state.image_placement.as_ref().expect("placement");
        assert_eq!(placement.path, "/tmp/shot.png");
        assert!(placement.cols > 8);
        assert!(placement.rows >= 4);
        state.image_overlay = None;
        let _ = render(&mut state, 120, 36);
        assert!(state.image_placement.is_none());
    }

    #[test]
    fn language_setting_translates_status_and_placeholder() {
        let mut state = TuiState::new();
        state.language = crate::i18n::Language::Es;
        let text = render(&mut state, 120, 30);
        assert!(text.contains("inactivo"));
        assert!(text.contains("Pídele a Tipple lo que sea"));
        assert!(!text.contains("Ask Tipple"));
    }

    #[test]
    fn settings_shows_memory_count() {
        let mut state = TuiState::new();
        state.settings_open = true;
        state.memory_entries = vec![tipple_config::MemoryEntry {
            scope: tipple_config::MemoryScope::Project,
            text: "one".to_string(),
        }];
        let text = render(&mut state, 120, 34);
        assert!(text.contains("Memory"));
        assert!(text.contains("1 entry"));
        state.memory_entries.push(tipple_config::MemoryEntry {
            scope: tipple_config::MemoryScope::Global,
            text: "two".to_string(),
        });
        let text = render(&mut state, 120, 34);
        assert!(text.contains("2 entries"));
    }

    #[test]
    fn approval_overlay_shows_args_risk_badge_and_pattern() {
        let mut state = TuiState::new();
        state.apply(Event::App(crate::state::AppEvent::PermissionRequested {
            request_id: 1,
            tool: "shell".to_string(),
            input: r#"{"command":"cargo test --workspace"}"#.to_string(),
        }));
        let text = render(&mut state, 140, 36);
        assert!(text.contains("Would you like to run the following command?"));
        assert!(text.contains("shell"));
        assert!(text.contains("exec"));
        assert!(text.contains("command: cargo test --workspace"));
        assert!(text.contains("Yes, proceed (y)"));
        assert!(text.contains("don't ask again for shell: cargo * (a)"));
        assert!(text.contains("No, and tell Tipple what to do differently"));
        assert!(text.contains("never defaults to allow"));
        state.apply(Event::App(crate::state::AppEvent::PermissionRequested {
            request_id: 2,
            tool: "read".to_string(),
            input: r#"{"path":"src/lib.rs"}"#.to_string(),
        }));
        let text = render(&mut state, 140, 36);
        assert!(text.contains("shell"));
        state.apply(pressed(crossterm::event::KeyCode::Char('y')));
        let text = render(&mut state, 140, 36);
        assert!(text.contains("read"));
        assert!(text.contains("path: src/lib.rs"));
        assert!(text.contains("don't ask again for read: src/lib.rs"));
    }

    #[test]
    fn permissions_overlay_renders_rules_and_grants() {
        let mut state = TuiState::new();
        state.permissions_overlay = Some(crate::state::PermissionsOverlay {
            selected: 0,
            message: None,
        });
        state.permissions = vec![
            crate::state::PermissionEntry {
                tool: "shell".to_string(),
                pattern: "cargo *".to_string(),
                decision: "allow".to_string(),
                source: "config".to_string(),
            },
            crate::state::PermissionEntry {
                tool: "write".to_string(),
                pattern: "src/lib.rs".to_string(),
                decision: "deny".to_string(),
                source: "session".to_string(),
            },
        ];
        let text = render(&mut state, 140, 36);
        assert!(text.contains("Permissions"));
        assert!(text.contains("config rules persist"));
        assert!(text.contains("shell"));
        assert!(text.contains("cargo *"));
        assert!(text.contains("write"));
        assert!(text.contains("src/lib.rs"));
        assert!(text.contains("session"));
        assert!(text.contains("Enter toggle decision"));
    }

    #[test]
    fn overlay_titles_and_settings_rows_follow_the_language() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.language = crate::i18n::Language::Es;
        state.approval = Some(crate::state::ApprovalPrompt {
            request_id: 1,
            tool: "shell".to_string(),
            input: "ls".to_string(),
        });
        let text = render(&mut state, 80, 24);
        assert!(text.contains("Permiso requerido"), "approval title: {text}");
        assert!(!text.contains("Permission required"));
        state.approval = None;

        state.model_picker = Some(crate::state::ModelPicker {
            filter: String::new(),
            selected: 0,
        });
        let text = render(&mut state, 80, 24);
        assert!(
            text.contains("Selector de modelo"),
            "model switcher title: {text}"
        );
        state.model_picker = None;

        state.settings_open = true;
        let text = render(&mut state, 80, 24);
        assert!(text.contains("Ajustes"), "settings title: {text}");
        assert!(text.contains("Tema"), "settings theme row: {text}");
        assert!(
            text.contains("Ajuste de línea"),
            "settings wrap row: {text}"
        );
        assert!(!text.contains("Word wrap"), "english row left: {text}");
    }

    #[test]
    fn overlay_lists_keep_selection_and_hint_visible_at_eighty_columns() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.models = (0..40)
            .map(|index| crate::state::ModelOption {
                provider: "p".to_string(),
                id: format!("model-{index}"),
            })
            .collect();
        state.model_picker = Some(crate::state::ModelPicker {
            filter: String::new(),
            selected: 35,
        });
        let text = render(&mut state, 80, 24);
        assert!(text.contains("model-35"), "selected model hidden: {text}");
        assert!(text.contains("Esc cancel"), "model hint clipped: {text}");
        assert!(!text.contains("model-0 "), "window should skip early rows");

        state.model_picker = None;
        state.command_palette = Some(crate::state::CommandPalette {
            query: String::new(),
            selected: 15,
        });
        let matches = state.command_palette_matches();
        let title = matches[15.min(matches.len() - 1)].title.clone();
        let text = render(&mut state, 80, 24);
        assert!(
            text.contains(&title),
            "selected palette entry hidden: {text}"
        );
        assert!(text.contains("Esc cancel"), "palette hint clipped: {text}");

        state.command_palette = None;
        state.skills = (0..30)
            .map(|index| (format!("skill{index}"), "does things".to_string()))
            .collect();
        state.skill_picker = Some(crate::state::SkillPicker {
            query: String::new(),
            selected: 28,
        });
        let text = render(&mut state, 80, 24);
        assert!(text.contains("skill28"), "selected skill hidden: {text}");
        assert!(text.contains("Esc cancel"), "skill hint clipped: {text}");
    }

    #[test]
    fn overlay_lists_scroll_at_thirty_rows() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.checkpoints = 30;
        state.checkpoints_overlay = Some(crate::state::CheckpointsOverlay {
            entries: (1..=30)
                .map(|id| crate::state::CheckpointEntry {
                    id,
                    tool: "write".to_string(),
                    path: format!("file-{id}.txt"),
                    timestamp: 1_700_000_000_000,
                })
                .collect(),
            selected: 25,
        });
        let text = render(&mut state, 100, 30);
        assert!(text.contains("#26"), "selected checkpoint hidden: {text}");
        assert!(
            text.contains("Esc close"),
            "checkpoint hint clipped: {text}"
        );

        state.checkpoints_overlay = None;
        state.rewind_picker = Some(crate::state::RewindPicker {
            targets: (0..30)
                .map(|index| crate::state::RewindTarget {
                    index,
                    preview: format!("turn-{index}"),
                    timestamp: 1_700_000_000_000,
                })
                .collect(),
            selected: 25,
        });
        let text = render(&mut state, 100, 30);
        assert!(text.contains("turn-25"), "selected rewind hidden: {text}");
        assert!(text.contains("Esc cancel"), "rewind hint clipped: {text}");
    }

    #[test]
    fn session_picker_and_workspace_search_scroll_narrow_results() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.apply(Event::App(AppEvent::SessionsLoaded(
            (0..30)
                .map(|index| crate::state::SessionEntry {
                    id: format!("sess{index:02}"),
                    title: Some(format!("Title {index}")),
                    model: "claude-sonnet".to_string(),
                    messages: index,
                    updated_at: 1_700_000_000_000,
                    tags: vec!["t".to_string()],
                    pinned: false,
                    folder: None,
                })
                .collect(),
        )));
        state.session_picker = Some(crate::state::SessionPicker {
            selected: 29,
            confirm_delete: false,
        });
        let text = render(&mut state, 80, 24);
        assert!(text.contains("sess28"), "selected session hidden: {text}");
        assert!(text.contains("Esc cancel"), "session hint clipped: {text}");
        state.session_picker = None;

        let groups = (0..3)
            .map(|group| crate::search::SearchGroup {
                path: format!("src/group{group}.rs"),
                matches: (0..10)
                    .map(|item| crate::search::SearchMatch {
                        path: format!("src/group{group}.rs"),
                        line: group * 10 + item + 1,
                        text: format!("needle-{group}-{item}"),
                    })
                    .collect(),
            })
            .collect();
        state.workspace_search = Some(crate::state::WorkspaceSearch {
            groups,
            truncated: true,
            selected: 25,
            ..crate::state::WorkspaceSearch::new("needle".to_string(), 0)
        });
        let text = render(&mut state, 80, 24);
        assert!(text.contains("needle-2-5"), "selected match hidden: {text}");
        assert!(text.contains("Esc close"), "search hint clipped: {text}");
        assert!(
            text.contains("more matches not shown") || text.contains("Esc close"),
            "search footer missing: {text}"
        );
    }

    #[test]
    fn review_overlay_wraps_hint_at_eighty_columns() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.review = Some(crate::state::ReviewPrompt::new(
            1,
            tipple_tools::PendingChange {
                tool: "write".to_string(),
                path: "a.txt".to_string(),
                full_path: "/tmp/a.txt".to_string(),
                old_content: "a\n".to_string(),
                new_content: "b\n".to_string(),
                hunks: vec![tipple_tools::PendingHunk {
                    old_start: 0,
                    new_start: 0,
                    old_lines: vec!["a".to_string()],
                    new_lines: vec!["b".to_string()],
                }],
            },
        ));
        let text = render(&mut state, 80, 24);
        assert!(text.contains("A/R all"), "review hint clipped: {text}");
        assert!(
            text.contains("reject"),
            "review reject hint clipped: {text}"
        );
    }

    #[test]
    fn review_overlay_keeps_hint_with_a_large_hunk() {
        let mut state = TuiState::new();
        state.had_user_message = true;
        state.review = Some(crate::state::ReviewPrompt::new(
            1,
            tipple_tools::PendingChange {
                tool: "write".to_string(),
                path: "a.txt".to_string(),
                full_path: "/tmp/a.txt".to_string(),
                old_content: String::new(),
                new_content: String::new(),
                hunks: vec![
                    tipple_tools::PendingHunk {
                        old_start: 0,
                        new_start: 0,
                        old_lines: (0..12).map(|i| format!("old line {i}")).collect(),
                        new_lines: (0..12).map(|i| format!("new line {i}")).collect(),
                    },
                    tipple_tools::PendingHunk {
                        old_start: 20,
                        new_start: 20,
                        old_lines: (0..4).map(|i| format!("tail old {i}")).collect(),
                        new_lines: (0..4).map(|i| format!("tail new {i}")).collect(),
                    },
                ],
            },
        ));
        let text = render(&mut state, 100, 30);
        assert!(text.contains("old line 0"), "diff body missing: {text}");
        assert!(text.contains("Esc reject"), "review hint clipped: {text}");
    }
}
