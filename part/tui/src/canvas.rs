use tipple_term::{Block as TermBlock, Cell, Scrollbar};
pub use tipple_term::{
    Buffer, Color, Constraint, ImageProtocol, Layout, Line, Modifier, Rect, Span, Style,
};

pub struct Block {
    inner: TermBlock,
    title: Option<String>,
}

impl Default for Block {
    fn default() -> Self {
        Self {
            inner: TermBlock::default(),
            title: None,
        }
    }
}

impl Block {
    pub fn bordered() -> Self {
        Self {
            inner: TermBlock::bordered(),
            title: None,
        }
    }

    pub fn title(mut self, title: Span) -> Self {
        self.title = Some(title.content);
        self.inner = self.inner.title(self.title.clone().unwrap_or_default());
        self
    }

    pub fn style(mut self, style: Style) -> Self {
        self.inner = self.inner.style(style);
        self
    }

    pub fn border_style(mut self, style: Style) -> Self {
        self.inner = self.inner.border_style(style);
        self
    }

    pub fn inner(&self, area: Rect) -> Rect {
        self.inner.inner(area)
    }

    fn render(&self, area: Rect, buffer: &mut Buffer) {
        self.inner.render(area, buffer);
    }
}

pub trait IntoLines {
    fn into_lines(self) -> Vec<Line>;
}

impl IntoLines for &str {
    fn into_lines(self) -> Vec<Line> {
        self.lines().map(Line::raw).collect()
    }
}

impl IntoLines for String {
    fn into_lines(self) -> Vec<Line> {
        self.lines().map(Line::raw).collect()
    }
}

impl IntoLines for Line {
    fn into_lines(self) -> Vec<Line> {
        vec![self]
    }
}

impl IntoLines for Span {
    fn into_lines(self) -> Vec<Line> {
        vec![Line::from(self)]
    }
}

impl IntoLines for Vec<Line> {
    fn into_lines(self) -> Vec<Line> {
        self
    }
}

impl IntoLines for Vec<Span> {
    fn into_lines(self) -> Vec<Line> {
        vec![Line::from(self)]
    }
}

pub struct Paragraph {
    lines: Vec<Line>,
    block: Option<Block>,
    style: Style,
}

impl Paragraph {
    pub fn new<T: IntoLines>(content: T) -> Self {
        Self {
            lines: content.into_lines(),
            block: None,
            style: Style::default(),
        }
    }

    pub fn block(mut self, block: Block) -> Self {
        self.block = Some(block);
        self
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }
}

pub struct Clear;

pub trait Widget {
    fn render(self, area: Rect, buffer: &mut Buffer);
}

impl Widget for Block {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        Block::render(&self, area, buffer);
    }
}

impl Widget for Paragraph {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        let area = if let Some(block) = &self.block {
            block.render(area, buffer);
            block.inner(area)
        } else {
            area
        };
        tipple_term::Paragraph::from_lines(self.lines)
            .style(self.style)
            .wrap(false)
            .render(area, buffer);
    }
}

impl Widget for Clear {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        for row in 0..area.height {
            for column in 0..area.width {
                let x = area.x.saturating_add(column) as usize;
                let y = area.y.saturating_add(row) as usize;
                buffer.set(x, y, Cell::default());
            }
        }
    }
}

pub struct Frame<'a> {
    buffer: &'a mut Buffer,
    cursor: Option<(u16, u16)>,
}

impl<'a> Frame<'a> {
    pub fn new(buffer: &'a mut Buffer) -> Self {
        Self {
            buffer,
            cursor: None,
        }
    }

    pub fn area(&self) -> Rect {
        Rect::new(
            0,
            0,
            self.buffer.width() as u16,
            self.buffer.height() as u16,
        )
    }

    pub fn render_widget<W: Widget>(&mut self, widget: W, area: Rect) {
        widget.render(area, self.buffer);
    }

    pub fn set_cursor_position(&mut self, position: (u16, u16)) {
        self.cursor = Some(position);
    }

    pub fn cursor_position(&self) -> Option<(u16, u16)> {
        self.cursor
    }

    pub fn scrollbar(
        &mut self,
        area: Rect,
        position: usize,
        content_length: usize,
        viewport_length: usize,
        style: Style,
        thumb_style: Style,
    ) {
        Scrollbar::vertical(position, content_length, viewport_length)
            .style(style)
            .thumb_style(thumb_style)
            .render(area, self.buffer);
    }

    pub fn dim_area(&mut self, area: Rect, color: Color) {
        for row in 0..area.height {
            for column in 0..area.width {
                let x = area.x.saturating_add(column) as usize;
                let y = area.y.saturating_add(row) as usize;
                if let Some(cell) = self.buffer.cell_mut(x, y) {
                    cell.fg = color;
                    cell.attrs.dim = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_and_paragraph_render_on_term_buffer() {
        let mut buffer = Buffer::new(12, 4);
        let block = Block::bordered()
            .border_style(Style::default().fg(Color::Indexed(2)))
            .title(Span::styled(" Demo ", Style::default().bold()));
        let mut frame = Frame::new(&mut buffer);
        frame.render_widget(
            Paragraph::new(vec![Line::from(Span::styled(
                "hello",
                Style::default().fg(Color::Indexed(1)),
            ))])
            .block(block),
            Rect::new(0, 0, 12, 4),
        );
        let text: String = buffer.cells().iter().map(|cell| cell.ch).collect();
        assert!(text.contains("Demo"));
        assert!(text.contains("hello"));
        assert_eq!(buffer.cell(0, 0).unwrap().ch, '┌');
    }

    #[test]
    fn clear_resets_cells_in_region() {
        let mut buffer = Buffer::new(4, 2);
        buffer.fill(Cell::new('x'));
        let mut frame = Frame::new(&mut buffer);
        frame.render_widget(Clear, Rect::new(1, 0, 2, 2));
        assert_eq!(buffer.cell(0, 0).unwrap().ch, 'x');
        assert_eq!(buffer.cell(1, 0).unwrap().ch, ' ');
        assert_eq!(buffer.cell(2, 1).unwrap().ch, ' ');
        assert_eq!(buffer.cell(3, 1).unwrap().ch, 'x');
    }
}
