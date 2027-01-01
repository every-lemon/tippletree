use crate::buffer::{char_width, Buffer, Cell};
use crate::layout::{Constraint, Direction, Layout, Rect};
use crate::style::{merge_spans, Alignment, Line, Style};

#[derive(Clone)]
struct StyledChar {
    ch: char,
    style: Style,
}

const TAB_WIDTH: usize = 4;

fn push_expanded(chars: &mut Vec<StyledChar>, ch: char, style: Style, column: &mut usize) {
    if ch == '\t' {
        let spaces = TAB_WIDTH - (*column % TAB_WIDTH);
        for _ in 0..spaces {
            chars.push(StyledChar { ch: ' ', style });
            *column += 1;
        }
        return;
    }
    chars.push(StyledChar { ch, style });
    *column += char_width(ch);
}

fn flatten_line(line: &Line, base: Style) -> Vec<StyledChar> {
    let mut chars = Vec::new();
    let mut column = 0usize;
    for span in merge_spans(line.spans.clone()) {
        let style = base.merge(span.style);
        for ch in span.content.chars() {
            push_expanded(&mut chars, ch, style, &mut column);
        }
    }
    chars
}

fn chars_width(chars: &[StyledChar]) -> usize {
    chars.iter().map(|item| char_width(item.ch)).sum()
}

fn trim_end_spaces(mut chars: Vec<StyledChar>) -> Vec<StyledChar> {
    while chars.last().map(|item| item.ch == ' ').unwrap_or(false) {
        chars.pop();
    }
    chars
}

fn wrap_chars(chars: &[StyledChar], max_width: usize) -> Vec<Vec<StyledChar>> {
    if max_width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut current: Vec<StyledChar> = Vec::new();
    let mut current_width = 0usize;
    for item in chars {
        let width = char_width(item.ch);
        if width == 0 {
            current.push(item.clone());
            continue;
        }
        if current_width + width > max_width && !current.is_empty() {
            if let Some(position) = current.iter().rposition(|value| value.ch == ' ') {
                let tail = current[position + 1..].to_vec();
                let line = current[..position].to_vec();
                lines.push(trim_end_spaces(line));
                current = tail;
                while current
                    .first()
                    .map(|value| value.ch == ' ')
                    .unwrap_or(false)
                {
                    current.remove(0);
                }
                current_width = chars_width(&current);
            } else {
                lines.push(std::mem::take(&mut current));
                current_width = 0;
            }
            if item.ch == ' ' && current.is_empty() {
                continue;
            }
        }
        current.push(item.clone());
        current_width += width;
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(trim_end_spaces(current));
    }
    lines
}

fn truncate_chars(chars: &[StyledChar], max_width: usize) -> Vec<StyledChar> {
    if max_width == 0 {
        return Vec::new();
    }
    if chars_width(chars) <= max_width {
        return chars.to_vec();
    }
    let ellipsis = '…';
    let ellipsis_width = char_width(ellipsis);
    if max_width < ellipsis_width {
        return Vec::new();
    }
    let budget = max_width - ellipsis_width;
    let mut out = Vec::new();
    let mut used = 0usize;
    for item in chars {
        let width = char_width(item.ch);
        if used + width > budget {
            break;
        }
        used += width;
        out.push(item.clone());
    }
    let style = out
        .last()
        .map(|item| item.style)
        .or_else(|| chars.first().map(|item| item.style))
        .unwrap_or_default();
    out.push(StyledChar {
        ch: ellipsis,
        style,
    });
    out
}

fn apply_style(mut cell: Cell, style: Style) -> Cell {
    cell.fg = style.fg;
    cell.bg = style.bg;
    cell.attrs = style.attrs;
    cell
}

fn fill_rect(buffer: &mut Buffer, area: Rect, style: Style) {
    for row in 0..area.height {
        for column in 0..area.width {
            let x = area.x.saturating_add(column) as usize;
            let y = area.y.saturating_add(row) as usize;
            if x < buffer.width() && y < buffer.height() {
                buffer.set(x, y, apply_style(Cell::default(), style));
            }
        }
    }
}

fn draw_chars(
    buffer: &mut Buffer,
    area: Rect,
    start_column: usize,
    row: u16,
    chars: &[StyledChar],
) {
    if row >= area.height {
        return;
    }
    let y = area.y.saturating_add(row) as usize;
    let max_column = area.width as usize;
    let mut column = start_column;
    let mut last_x: Option<usize> = None;
    for item in chars {
        let width = char_width(item.ch);
        if width == 0 {
            if item.ch.is_control() {
                continue;
            }
            if let Some(x) = last_x.or_else(|| previous_cell(buffer, area, column, y)) {
                if let Some(mut cell) = buffer.cell(x, y) {
                    if cell.push_combining(item.ch) {
                        buffer.set(x, y, cell);
                    }
                }
            }
            continue;
        }
        if column + width > max_column {
            break;
        }
        let x = area.x.saturating_add(column as u16) as usize;
        let mut cell = Cell::new(item.ch);
        cell = apply_style(cell, item.style);
        cell.width = width as u8;
        buffer.set(x, y, cell);
        last_x = Some(x);
        column += width;
    }
}

fn previous_cell(buffer: &Buffer, area: Rect, column: usize, y: usize) -> Option<usize> {
    if column == 0 {
        return None;
    }
    let mut x = area.x.saturating_add((column - 1) as u16) as usize;
    let start = area.x as usize;
    while x > start
        && buffer
            .cell(x, y)
            .map(|cell| cell.width == 0)
            .unwrap_or(false)
    {
        x -= 1;
    }
    buffer.cell(x, y).filter(|cell| cell.width > 0).map(|_| x)
}

fn draw_text(buffer: &mut Buffer, area: Rect, row: u16, text: &str, style: Style) {
    if row >= area.height || area.width == 0 {
        return;
    }
    let mut chars = Vec::new();
    let mut column = 0usize;
    for ch in text.chars() {
        push_expanded(&mut chars, ch, style, &mut column);
    }
    let truncated = truncate_chars(&chars, area.width as usize);
    draw_chars(buffer, area, 0, row, &truncated);
}

pub struct Block {
    bordered: bool,
    title: Option<String>,
    title_alignment: Alignment,
    style: Style,
    border_style: Style,
}

impl Default for Block {
    fn default() -> Self {
        Self::new()
    }
}

impl Block {
    pub fn new() -> Self {
        Self {
            bordered: false,
            title: None,
            title_alignment: Alignment::Left,
            style: Style::default(),
            border_style: Style::default(),
        }
    }

    pub fn bordered() -> Self {
        Self {
            bordered: true,
            ..Self::new()
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn title_alignment(mut self, alignment: Alignment) -> Self {
        self.title_alignment = alignment;
        self
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub fn border_style(mut self, style: Style) -> Self {
        self.border_style = style;
        self
    }

    pub fn inner(&self, area: Rect) -> Rect {
        if self.bordered {
            Rect {
                x: area.x.saturating_add(1),
                y: area.y.saturating_add(1),
                width: area.width.saturating_sub(2),
                height: area.height.saturating_sub(2),
            }
        } else {
            area
        }
    }

    pub fn render(&self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        if self.style != Style::default() {
            fill_rect(buffer, area, self.style);
        }
        if !self.bordered || area.width < 2 || area.height < 2 {
            return;
        }
        let x0 = area.x as usize;
        let y0 = area.y as usize;
        let x1 = area.x.saturating_add(area.width - 1) as usize;
        let y1 = area.y.saturating_add(area.height - 1) as usize;
        let mut corner = |x: usize, y: usize, ch: char| {
            let mut cell = Cell::new(ch);
            cell = apply_style(cell, self.border_style);
            buffer.set(x, y, cell);
        };
        corner(x0, y0, '┌');
        corner(x1, y0, '┐');
        corner(x0, y1, '└');
        corner(x1, y1, '┘');
        for x in (x0 + 1)..x1 {
            corner(x, y0, '─');
            corner(x, y1, '─');
        }
        for y in (y0 + 1)..y1 {
            corner(x0, y, '│');
            corner(x1, y, '│');
        }
        if let Some(title) = &self.title {
            let available = area.width.saturating_sub(2) as usize;
            let chars: Vec<StyledChar> = title
                .chars()
                .map(|ch| StyledChar {
                    ch,
                    style: self.border_style,
                })
                .collect();
            let truncated = truncate_chars(&chars, available);
            let width = chars_width(&truncated);
            let offset = self
                .title_alignment
                .offset(width, available)
                .min(available.saturating_sub(width));
            draw_chars(
                buffer,
                Rect {
                    x: area.x.saturating_add(1),
                    y: area.y,
                    width: area.width.saturating_sub(2),
                    height: 1,
                },
                offset,
                0,
                &truncated,
            );
        }
    }
}

pub struct Paragraph {
    lines: Vec<Line>,
    style: Style,
    alignment: Alignment,
    wrap: bool,
}

impl Paragraph {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let lines = text.lines().map(Line::raw).collect();
        Self {
            lines,
            style: Style::default(),
            alignment: Alignment::Left,
            wrap: false,
        }
    }

    pub fn from_lines(lines: Vec<Line>) -> Self {
        Self {
            lines,
            style: Style::default(),
            alignment: Alignment::Left,
            wrap: false,
        }
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    pub fn render(&self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        if self.style != Style::default() {
            fill_rect(buffer, area, self.style);
        }
        let mut rows: Vec<Vec<StyledChar>> = Vec::new();
        for line in &self.lines {
            let chars = flatten_line(line, self.style);
            if self.wrap {
                rows.extend(wrap_chars(&chars, area.width as usize));
            } else {
                rows.push(truncate_chars(&chars, area.width as usize));
            }
        }
        for (row, chars) in rows.iter().take(area.height as usize).enumerate() {
            let width = chars_width(chars);
            let offset = self.alignment.offset(width, area.width as usize);
            draw_chars(buffer, area, offset, row as u16, chars);
        }
    }
}

pub struct List {
    items: Vec<Line>,
    selected: Option<usize>,
    scroll: usize,
    style: Style,
    highlight_style: Style,
}

impl List {
    pub fn new<I, S>(items: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            items: items
                .into_iter()
                .map(|item| Line::raw(item.into()))
                .collect(),
            selected: None,
            scroll: 0,
            style: Style::default(),
            highlight_style: Style::default().reverse(),
        }
    }

    pub fn new_lines(items: Vec<Line>) -> Self {
        Self {
            items,
            selected: None,
            scroll: 0,
            style: Style::default(),
            highlight_style: Style::default().reverse(),
        }
    }

    pub fn selected(mut self, selected: Option<usize>) -> Self {
        self.selected = selected;
        self
    }

    pub fn scroll(mut self, scroll: usize) -> Self {
        self.scroll = scroll;
        self
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub fn highlight_style(mut self, style: Style) -> Self {
        self.highlight_style = style;
        self
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll
    }

    pub fn render(&mut self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let height = area.height as usize;
        if height == 0 {
            return;
        }
        if let Some(selected) = self.selected {
            if selected < self.scroll {
                self.scroll = selected;
            } else if selected >= self.scroll + height {
                self.scroll = selected + 1 - height;
            }
        }
        let max_scroll = self.items.len().saturating_sub(height);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
        for row in 0..height {
            let index = self.scroll + row;
            let selected = self.selected == Some(index);
            let style = if selected {
                self.highlight_style
            } else {
                self.style
            };
            if style != Style::default() {
                fill_rect(
                    buffer,
                    Rect {
                        x: area.x,
                        y: area.y.saturating_add(row as u16),
                        width: area.width,
                        height: 1,
                    },
                    style,
                );
            }
            if let Some(line) = self.items.get(index) {
                let chars = truncate_chars(&flatten_line(line, style), area.width as usize);
                draw_chars(buffer, area, 0, row as u16, &chars);
            }
        }
    }
}

pub struct Table {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    constraints: Vec<Constraint>,
    selected: Option<usize>,
    scroll: usize,
    style: Style,
    header_style: Style,
    highlight_style: Style,
}

impl Table {
    pub fn new(headers: Vec<String>, rows: Vec<Vec<String>>) -> Self {
        let constraints = vec![Constraint::Fill(1); headers.len()];
        Self {
            headers,
            rows,
            constraints,
            selected: None,
            scroll: 0,
            style: Style::default(),
            header_style: Style::default().bold(),
            highlight_style: Style::default().reverse(),
        }
    }

    pub fn constraints(mut self, constraints: Vec<Constraint>) -> Self {
        self.constraints = constraints;
        self
    }

    pub fn selected(mut self, selected: Option<usize>) -> Self {
        self.selected = selected;
        self
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub fn header_style(mut self, style: Style) -> Self {
        self.header_style = style;
        self
    }

    pub fn highlight_style(mut self, style: Style) -> Self {
        self.highlight_style = style;
        self
    }

    pub fn render(&mut self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() || area.height == 0 {
            return;
        }
        let columns = Layout::horizontal(self.constraints.clone()).split(area);
        for (column, header) in columns.iter().zip(self.headers.iter()) {
            if column.width > 0 {
                draw_text(buffer, *column, 0, header, self.header_style);
            }
        }
        if area.height == 1 {
            return;
        }
        let rows_area = Rect {
            x: area.x,
            y: area.y.saturating_add(1),
            width: area.width,
            height: area.height - 1,
        };
        let height = rows_area.height as usize;
        if let Some(selected) = self.selected {
            if selected < self.scroll {
                self.scroll = selected;
            } else if selected >= self.scroll + height {
                self.scroll = selected + 1 - height;
            }
        }
        let max_scroll = self.rows.len().saturating_sub(height);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
        for row in 0..height {
            let index = self.scroll + row;
            let selected = self.selected == Some(index);
            let row_style = if selected {
                self.highlight_style
            } else {
                self.style
            };
            if row_style != Style::default() {
                fill_rect(
                    buffer,
                    Rect {
                        x: rows_area.x,
                        y: rows_area.y.saturating_add(row as u16),
                        width: rows_area.width,
                        height: 1,
                    },
                    row_style,
                );
            }
            if let Some(values) = self.rows.get(index) {
                for (column, value) in columns.iter().zip(values.iter()) {
                    let clipped = Rect {
                        x: column.x,
                        y: rows_area.y.saturating_add(row as u16),
                        width: column.width,
                        height: 1,
                    };
                    draw_text(buffer, clipped, 0, value, row_style);
                }
            }
        }
    }
}

pub struct Scrollbar {
    position: usize,
    content_length: usize,
    viewport_length: usize,
    direction: Direction,
    style: Style,
    thumb_style: Style,
}

impl Scrollbar {
    pub fn vertical(position: usize, content_length: usize, viewport_length: usize) -> Self {
        Self {
            position,
            content_length,
            viewport_length,
            direction: Direction::Vertical,
            style: Style::default(),
            thumb_style: Style::default().reverse(),
        }
    }

    pub fn horizontal(position: usize, content_length: usize, viewport_length: usize) -> Self {
        Self {
            position,
            content_length,
            viewport_length,
            direction: Direction::Horizontal,
            style: Style::default(),
            thumb_style: Style::default().reverse(),
        }
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub fn thumb_style(mut self, style: Style) -> Self {
        self.thumb_style = style;
        self
    }

    pub fn render(&self, area: Rect, buffer: &mut Buffer) {
        let length = match self.direction {
            Direction::Vertical => area.height as usize,
            Direction::Horizontal => area.width as usize,
        };
        if length == 0 {
            return;
        }
        let content = self.content_length.max(self.viewport_length.max(1));
        let viewport = self.viewport_length.max(1).min(content);
        let thumb_length = ((viewport * length) / content).max(1).min(length);
        let max_position = content.saturating_sub(viewport);
        let start = if max_position == 0 {
            0
        } else {
            (self.position.min(max_position) * (length - thumb_length)) / max_position
        };
        for index in 0..length {
            let thumb = index >= start && index < start + thumb_length;
            let ch = if self.direction == Direction::Vertical {
                if thumb {
                    '█'
                } else {
                    '░'
                }
            } else if thumb {
                '█'
            } else {
                '░'
            };
            let style = if thumb { self.thumb_style } else { self.style };
            let mut cell = Cell::new(ch);
            cell = apply_style(cell, style);
            match self.direction {
                Direction::Vertical => {
                    buffer.set(
                        area.x as usize,
                        area.y.saturating_add(index as u16) as usize,
                        cell,
                    );
                }
                Direction::Horizontal => {
                    buffer.set(
                        area.x.saturating_add(index as u16) as usize,
                        area.y as usize,
                        cell,
                    );
                }
            }
        }
    }
}

pub struct LineInput {
    chars: Vec<char>,
    cursor: usize,
    style: Style,
}

impl Default for LineInput {
    fn default() -> Self {
        Self::new()
    }
}

impl LineInput {
    pub fn new() -> Self {
        Self {
            chars: Vec::new(),
            cursor: 0,
            style: Style::default(),
        }
    }

    pub fn with_text(text: impl Into<String>) -> Self {
        let chars: Vec<char> = text.into().chars().collect();
        let cursor = chars.len();
        Self {
            chars,
            cursor,
            style: Style::default(),
        }
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub fn value(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn insert_char(&mut self, ch: char) {
        self.chars.insert(self.cursor, ch);
        self.cursor += 1;
    }

    pub fn insert_str(&mut self, text: &str) {
        for ch in text.chars() {
            self.insert_char(ch);
        }
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.chars.remove(self.cursor);
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.chars.len() {
            self.chars.remove(self.cursor);
        }
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.chars.len());
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.chars.len();
    }

    pub fn render(&self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        if self.style != Style::default() {
            fill_rect(buffer, area, self.style);
        }
        let mut column = 0usize;
        let mut last_x: Option<usize> = None;
        for (index, ch) in self.chars.iter().enumerate() {
            let width = char_width(*ch);
            if width == 0 {
                if ch.is_control() {
                    continue;
                }
                if let Some(x) = last_x {
                    if let Some(mut cell) = buffer.cell(x, area.y as usize) {
                        if cell.push_combining(*ch) {
                            buffer.set(x, area.y as usize, cell);
                        }
                    }
                }
                continue;
            }
            if column + width > area.width as usize {
                break;
            }
            let mut style = self.style;
            if index == self.cursor {
                style = style.reverse();
            }
            let mut cell = Cell::new(*ch);
            cell = apply_style(cell, style);
            let x = area.x.saturating_add(column as u16) as usize;
            buffer.set(x, area.y as usize, cell);
            last_x = Some(x);
            column += width;
        }
        if self.cursor >= self.chars.len() && column < area.width as usize {
            let mut cell = Cell::new(' ');
            cell = apply_style(cell, self.style.reverse());
            buffer.set(
                area.x.saturating_add(column as u16) as usize,
                area.y as usize,
                cell,
            );
        }
    }
}

pub struct TextArea {
    lines: Vec<Vec<char>>,
    cursor_row: usize,
    cursor_column: usize,
    style: Style,
}

impl Default for TextArea {
    fn default() -> Self {
        Self::new()
    }
}

impl TextArea {
    pub fn new() -> Self {
        Self {
            lines: vec![Vec::new()],
            cursor_row: 0,
            cursor_column: 0,
            style: Style::default(),
        }
    }

    pub fn with_text(text: impl Into<String>) -> Self {
        let lines: Vec<Vec<char>> = text
            .into()
            .split('\n')
            .map(|line| line.chars().collect())
            .collect();
        let cursor_row = lines.len().saturating_sub(1);
        let cursor_column = lines.last().map(Vec::len).unwrap_or(0);
        Self {
            lines: if lines.is_empty() {
                vec![Vec::new()]
            } else {
                lines
            },
            cursor_row,
            cursor_column,
            style: Style::default(),
        }
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub fn value(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.cursor_row, self.cursor_column)
    }

    pub fn insert_char(&mut self, ch: char) {
        if ch == '\n' {
            let rest: Vec<char> = self.lines[self.cursor_row].split_off(self.cursor_column);
            self.cursor_row += 1;
            self.cursor_column = 0;
            self.lines.insert(self.cursor_row, rest);
        } else {
            self.lines[self.cursor_row].insert(self.cursor_column, ch);
            self.cursor_column += 1;
        }
    }

    pub fn insert_str(&mut self, text: &str) {
        for ch in text.chars() {
            self.insert_char(ch);
        }
    }

    pub fn backspace(&mut self) {
        if self.cursor_column > 0 {
            self.cursor_column -= 1;
            self.lines[self.cursor_row].remove(self.cursor_column);
        } else if self.cursor_row > 0 {
            let current = self.lines.remove(self.cursor_row);
            self.cursor_row -= 1;
            self.cursor_column = self.lines[self.cursor_row].len();
            self.lines[self.cursor_row].extend(current);
        }
    }

    pub fn delete(&mut self) {
        let len = self.lines[self.cursor_row].len();
        if self.cursor_column < len {
            self.lines[self.cursor_row].remove(self.cursor_column);
        } else if self.cursor_row + 1 < self.lines.len() {
            let next = self.lines.remove(self.cursor_row + 1);
            self.lines[self.cursor_row].extend(next);
        }
    }

    pub fn move_left(&mut self) {
        if self.cursor_column > 0 {
            self.cursor_column -= 1;
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
            self.cursor_column = self.lines[self.cursor_row].len();
        }
    }

    pub fn move_right(&mut self) {
        if self.cursor_column < self.lines[self.cursor_row].len() {
            self.cursor_column += 1;
        } else if self.cursor_row + 1 < self.lines.len() {
            self.cursor_row += 1;
            self.cursor_column = 0;
        }
    }

    pub fn move_up(&mut self) {
        if self.cursor_row > 0 {
            self.cursor_row -= 1;
            self.cursor_column = self.cursor_column.min(self.lines[self.cursor_row].len());
        }
    }

    pub fn move_down(&mut self) {
        if self.cursor_row + 1 < self.lines.len() {
            self.cursor_row += 1;
            self.cursor_column = self.cursor_column.min(self.lines[self.cursor_row].len());
        }
    }

    pub fn home(&mut self) {
        self.cursor_column = 0;
    }

    pub fn end(&mut self) {
        self.cursor_column = self.lines[self.cursor_row].len();
    }

    pub fn render(&self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        if self.style != Style::default() {
            fill_rect(buffer, area, self.style);
        }
        for (row, line) in self.lines.iter().take(area.height as usize).enumerate() {
            let mut column = 0usize;
            let mut last_x: Option<usize> = None;
            let y = area.y.saturating_add(row as u16) as usize;
            for (index, ch) in line.iter().enumerate() {
                let width = char_width(*ch);
                if width == 0 {
                    if ch.is_control() {
                        continue;
                    }
                    if let Some(x) = last_x {
                        if let Some(mut cell) = buffer.cell(x, y) {
                            if cell.push_combining(*ch) {
                                buffer.set(x, y, cell);
                            }
                        }
                    }
                    continue;
                }
                if column + width > area.width as usize {
                    break;
                }
                let mut style = self.style;
                if row == self.cursor_row && index == self.cursor_column {
                    style = style.reverse();
                }
                let mut cell = Cell::new(*ch);
                cell = apply_style(cell, style);
                let x = area.x.saturating_add(column as u16) as usize;
                buffer.set(x, y, cell);
                last_x = Some(x);
                column += width;
            }
            if row == self.cursor_row
                && self.cursor_column >= line.len()
                && column < area.width as usize
            {
                let mut cell = Cell::new(' ');
                cell = apply_style(cell, self.style.reverse());
                buffer.set(
                    area.x.saturating_add(column as u16) as usize,
                    area.y.saturating_add(row as u16) as usize,
                    cell,
                );
            }
        }
    }
}

pub struct Overlay;

impl Overlay {
    pub fn dim(buffer: &mut Buffer, area: Rect) {
        for row in 0..area.height {
            for column in 0..area.width {
                let x = area.x.saturating_add(column) as usize;
                let y = area.y.saturating_add(row) as usize;
                if let Some(cell) = buffer.cell(x, y) {
                    let mut updated = cell;
                    updated.attrs.dim = true;
                    buffer.set(x, y, updated);
                }
            }
        }
    }

    pub fn clear(buffer: &mut Buffer, area: Rect, style: Style) {
        fill_rect(buffer, area, style);
    }

    pub fn modal(buffer: &mut Buffer, area: Rect, style: Style) {
        Self::dim(buffer, area);
        Self::clear(buffer, area, style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::{char_width, Color};
    use crate::style::Span;

    fn row_text(buffer: &Buffer, row: usize) -> String {
        let mut text = String::new();
        let mut column = 0usize;
        while column < buffer.width() {
            if let Some(cell) = buffer.cell(column, row) {
                if cell.width > 0 {
                    text.push(cell.ch);
                    for mark in cell.combining() {
                        text.push(*mark);
                    }
                }
                column += 1;
            } else {
                break;
            }
        }
        text.trim_end().to_string()
    }

    #[test]
    fn line_input_and_text_area_keep_combining_marks() {
        let mut input = Buffer::new(8, 1);
        LineInput::with_text("cafe\u{0301} x").render(Rect::new(0, 0, 8, 1), &mut input);
        let cell = input.cell(3, 0).unwrap();
        assert_eq!(cell.ch, 'e');
        assert_eq!(cell.combining(), &['\u{0301}']);
        assert_eq!(row_text(&input, 0), "cafe\u{0301} x");
        let mut area = Buffer::new(8, 1);
        let mut text_area = TextArea::with_text("\u{0301}界\u{0301}");
        text_area.render(Rect::new(0, 0, 8, 1), &mut area);
        assert_eq!(row_text(&area, 0), "界\u{0301}");
        assert_eq!(area.cell(0, 0).unwrap().ch, '界');
        assert_eq!(area.cell(0, 0).unwrap().combining(), &['\u{0301}']);
    }

    #[test]
    fn tabs_expand_to_tab_stops_in_paragraphs() {
        let mut buffer = Buffer::new(20, 1);
        Paragraph::new("\tx\ty").render(Rect::new(0, 0, 20, 1), &mut buffer);
        assert_eq!(row_text(&buffer, 0), "    x   y");
        let mut wide = Buffer::new(12, 1);
        Paragraph::new("界\ta").render(Rect::new(0, 0, 12, 1), &mut wide);
        assert_eq!(row_text(&wide, 0), "界  a");
        let mut table = Buffer::new(10, 2);
        Table::new(vec!["A\tB".to_string()], vec![vec!["c\td".to_string()]])
            .render(Rect::new(0, 0, 10, 2), &mut table);
        assert!(
            row_text(&table, 0).starts_with("A   B"),
            "{:?}",
            row_text(&table, 0)
        );
    }

    #[test]
    fn paragraph_wraps_and_truncates() {
        let mut buffer = Buffer::new(7, 3);
        let paragraph = Paragraph::new("hello world").wrap(true);
        paragraph.render(Rect::new(0, 0, 7, 3), &mut buffer);
        assert_eq!(row_text(&buffer, 0), "hello");
        assert_eq!(row_text(&buffer, 1), "world");
        let mut truncated = Buffer::new(7, 1);
        Paragraph::new("abcdefghij").render(Rect::new(0, 0, 7, 1), &mut truncated);
        assert_eq!(row_text(&truncated, 0), "abcdef…");
    }

    #[test]
    fn styled_spans_render_styles() {
        let mut buffer = Buffer::new(12, 1);
        let style = Style::default().fg(Color::Rgb(255, 0, 0)).bold();
        let line = Line::from_spans(vec![
            Span::styled("hot", style),
            Span::styled("cold", Style::default().fg(Color::Indexed(4))),
        ]);
        Paragraph::from_lines(vec![line]).render(Rect::new(0, 0, 12, 1), &mut buffer);
        assert_eq!(buffer.cell(0, 0).unwrap().ch, 'h');
        assert_eq!(buffer.cell(0, 0).unwrap().fg, Color::Rgb(255, 0, 0));
        assert!(buffer.cell(0, 0).unwrap().attrs.bold);
        assert_eq!(buffer.cell(3, 0).unwrap().fg, Color::Indexed(4));
        assert_eq!(row_text(&buffer, 0), "hotcold");
    }

    #[test]
    fn block_paragraph_and_table_render() {
        let mut buffer = Buffer::new(20, 6);
        let block = Block::bordered().title(" Demo ");
        block.render(Rect::new(0, 0, 20, 6), &mut buffer);
        let inner = block.inner(Rect::new(0, 0, 20, 6));
        Paragraph::new("hello").render(inner, &mut buffer);
        assert_eq!(row_text(&buffer, 0), "┌ Demo ────────────┐");
        assert!(row_text(&buffer, 1).contains("hello"));
        let mut table = Buffer::new(20, 4);
        let mut widget = Table::new(
            vec!["Name".to_string(), "Age".to_string()],
            vec![
                vec!["Ada".to_string(), "36".to_string()],
                vec!["Linus".to_string(), "55".to_string()],
            ],
        )
        .selected(Some(1));
        widget.render(Rect::new(0, 0, 20, 4), &mut table);
        assert!(row_text(&table, 0).contains("Name"));
        assert!(row_text(&table, 0).contains("Age"));
        assert!(row_text(&table, 2).contains("Linus"));
    }

    #[test]
    fn list_scroll_window_tracks_selection() {
        let mut buffer = Buffer::new(10, 2);
        let mut list = List::new(["one", "two", "three", "four"]).selected(Some(3));
        list.render(Rect::new(0, 0, 10, 2), &mut buffer);
        assert_eq!(list.scroll_offset(), 2);
        assert_eq!(row_text(&buffer, 0), "three");
        assert_eq!(row_text(&buffer, 1), "four");
        assert!(buffer.cell(0, 1).unwrap().attrs.reverse);
    }

    #[test]
    fn cjk_cell_width_and_buffer_placement() {
        assert_eq!(char_width('界'), 2);
        let mut buffer = Buffer::new(8, 1);
        Paragraph::new("a界b").render(Rect::new(0, 0, 8, 1), &mut buffer);
        assert_eq!(buffer.cell(0, 0).unwrap().ch, 'a');
        assert_eq!(buffer.cell(1, 0).unwrap().ch, '界');
        assert_eq!(buffer.cell(1, 0).unwrap().width, 2);
        assert_eq!(buffer.cell(2, 0).unwrap().width, 0);
        assert_eq!(buffer.cell(3, 0).unwrap().ch, 'b');
        assert_eq!(row_text(&buffer, 0), "a界b");
    }

    #[test]
    fn combining_marks_attach_to_the_previous_cell() {
        let mut buffer = Buffer::new(8, 1);
        Paragraph::new("cafe\u{0301} ok").render(Rect::new(0, 0, 8, 1), &mut buffer);
        let cell = buffer.cell(3, 0).unwrap();
        assert_eq!(cell.ch, 'e');
        assert_eq!(cell.combining(), &['\u{0301}']);
        assert_eq!(cell.width, 1);
        assert_eq!(buffer.cell(4, 0).unwrap().ch, ' ');
        assert_eq!(row_text(&buffer, 0), "cafe\u{0301} ok");
        let mut wide = Buffer::new(4, 1);
        Paragraph::new("界\u{0301}").render(Rect::new(0, 0, 4, 1), &mut wide);
        assert_eq!(wide.cell(0, 0).unwrap().ch, '界');
        assert_eq!(wide.cell(0, 0).unwrap().combining(), &['\u{0301}']);
        let mut leading = Buffer::new(4, 1);
        Paragraph::new("\u{0301}a").render(Rect::new(0, 0, 4, 1), &mut leading);
        assert_eq!(leading.cell(0, 0).unwrap().combining_len, 0);
        assert_eq!(leading.cell(0, 0).unwrap().ch, 'a');
    }

    #[test]
    fn scrollbar_input_and_overlay() {
        let mut buffer = Buffer::new(10, 5);
        Scrollbar::vertical(5, 20, 5).render(Rect::new(9, 0, 1, 5), &mut buffer);
        assert!(matches!(buffer.cell(9, 0).unwrap().ch, '░' | '█'));
        let mut input = LineInput::with_text("ab");
        input.insert_char('c');
        input.move_left();
        input.backspace();
        assert_eq!(input.value(), "ac");
        input.render(Rect::new(0, 0, 10, 1), &mut buffer);
        assert!(buffer.cell(1, 0).unwrap().attrs.reverse);
        let mut area = Buffer::new(4, 2);
        Paragraph::new("abcd").render(Rect::new(0, 0, 4, 2), &mut area);
        Overlay::dim(&mut area, Rect::new(0, 0, 2, 1));
        assert!(area.cell(0, 0).unwrap().attrs.dim);
        assert!(!area.cell(3, 0).unwrap().attrs.dim);
        let mut text = TextArea::with_text("ab");
        text.insert_str("\ncd");
        text.backspace();
        assert_eq!(text.value(), "ab\nc");
    }

    fn snapshot(buffer: &Buffer) -> String {
        let mut output = String::new();
        for row in 0..buffer.height() {
            output.push_str(&row_text(buffer, row));
            output.push('\n');
        }
        output
    }

    #[test]
    fn golden_sample_screen_snapshot() {
        let mut buffer = Buffer::new(30, 7);
        let block = Block::bordered().title(" TippleTree ");
        let outer = Rect::new(0, 0, 30, 7);
        block.render(outer, &mut buffer);
        let inner = block.inner(outer);
        let rows = Layout::vertical(vec![Constraint::Length(1), Constraint::Fill(1)]).split(inner);
        Paragraph::new("Hello 世界").render(rows[0], &mut buffer);
        let mut list = List::new(["alpha", "beta", "gamma"]).selected(Some(1));
        list.render(
            Rect {
                width: 12,
                height: 4,
                ..rows[1]
            },
            &mut buffer,
        );
        Scrollbar::vertical(2, 8, 4).render(
            Rect {
                x: 28,
                y: 1,
                width: 1,
                height: 5,
            },
            &mut buffer,
        );
        let expected = "┌ TippleTree ────────────────┐\n│Hello 世界                 ░│\n│alpha                      █│\n│beta                       █│\n│gamma                      ░│\n│                           ░│\n└────────────────────────────┘\n";
        assert_eq!(snapshot(&buffer), expected);
    }
}
