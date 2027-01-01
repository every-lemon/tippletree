use std::io::{self, Write};

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::Cell as RatCell;
use ratatui::layout::{Position, Size};
use ratatui::style::{Color as RatColor, Modifier as RatModifier};
use tipple_term::{Attrs, Buffer, Cell, Color, DiffRenderer};


fn convert_color(color: RatColor) -> Color {
    match color {
        RatColor::Reset => Color::Default,
        RatColor::Black => Color::Indexed(0),
        RatColor::Red => Color::Indexed(1),
        RatColor::Green => Color::Indexed(2),
        RatColor::Yellow => Color::Indexed(3),
        RatColor::Blue => Color::Indexed(4),
        RatColor::Magenta => Color::Indexed(5),
        RatColor::Cyan => Color::Indexed(6),
        RatColor::Gray => Color::Indexed(7),
        RatColor::DarkGray => Color::Indexed(8),
        RatColor::LightRed => Color::Indexed(9),
        RatColor::LightGreen => Color::Indexed(10),
        RatColor::LightYellow => Color::Indexed(11),
        RatColor::LightBlue => Color::Indexed(12),
        RatColor::LightMagenta => Color::Indexed(13),
        RatColor::LightCyan => Color::Indexed(14),
        RatColor::White => Color::Indexed(15),
        RatColor::Indexed(index) => Color::Indexed(index),
        RatColor::Rgb(red, green, blue) => Color::Rgb(red, green, blue),
    }
}

fn convert_modifiers(modifier: RatModifier) -> Attrs {
    Attrs {
        bold: modifier.contains(RatModifier::BOLD),
        dim: modifier.contains(RatModifier::DIM),
        italic: modifier.contains(RatModifier::ITALIC),
        underline: modifier.contains(RatModifier::UNDERLINED),
        blink: modifier.contains(RatModifier::SLOW_BLINK)
            || modifier.contains(RatModifier::RAPID_BLINK),
        reverse: modifier.contains(RatModifier::REVERSED),
        hidden: modifier.contains(RatModifier::HIDDEN),
        strikethrough: modifier.contains(RatModifier::CROSSED_OUT),
    }
}

fn convert_cell(cell: &RatCell) -> Option<Cell> {
    if cell.skip {
        return None;
    }
    let ch = cell.symbol().chars().next().unwrap_or(' ');
    let attrs = convert_modifiers(cell.modifier);
    let mut converted = Cell::new(ch);
    converted.fg = convert_color(cell.fg);
    converted.bg = convert_color(cell.bg);
    converted.attrs = attrs;
    Some(converted)
}

pub struct TermBackend {
    buffer: Buffer,
    renderer: DiffRenderer,
    size: (u16, u16),
    cursor: Position,
    cursor_visible: bool,
    last_cursor_visible: Option<bool>,
    last_cursor: Option<Position>,
}

impl TermBackend {
    pub fn new() -> io::Result<Self> {
        let size = tipple_term::terminal_size().unwrap_or((80, 24));
        Ok(Self {
            buffer: Buffer::new(size.0 as usize, size.1 as usize),
            renderer: DiffRenderer::new(),
            size,
            cursor: Position { x: 0, y: 0 },
            cursor_visible: true,
            last_cursor_visible: None,
            last_cursor: None,
        })
    }

    fn refresh_size(&mut self) {
        if let Ok((width, height)) = tipple_term::terminal_size() {
            if (width, height) != self.size {
                self.size = (width, height);
                self.buffer.resize(width as usize, height as usize);
            }
        }
    }
}

impl Backend for TermBackend {
    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a RatCell)>,
    {
        self.refresh_size();
        for (x, y, cell) in content {
            if let Some(converted) = convert_cell(cell) {
                self.buffer.set(x as usize, y as usize, converted);
            }
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.cursor_visible = false;
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.cursor_visible = true;
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(self.cursor)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.cursor = position.into();
        self.cursor_visible = true;
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.buffer.fill(Cell::default());
        Ok(())
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        match clear_type {
            ClearType::All => self.clear(),
            _ => Ok(()),
        }
    }

    fn size(&self) -> io::Result<Size> {
        let (width, height) = tipple_term::terminal_size().unwrap_or(self.size);
        Ok(Size::new(width, height))
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        let (width, height) = tipple_term::terminal_size().unwrap_or(self.size);
        Ok(WindowSize {
            columns_rows: Size::new(width, height),
            pixels: Size::new(0, 0),
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        let output = self.renderer.render(&self.buffer);
        let mut stdout = io::stdout();
        stdout.write_all(output.as_bytes())?;
        if self.cursor_visible {
            if self.last_cursor != Some(self.cursor) || self.last_cursor_visible != Some(true) {
                write!(
                    stdout,
                    "\x1b[{};{}H",
                    self.cursor.y.saturating_add(1),
                    self.cursor.x.saturating_add(1)
                )?;
            }
            if self.last_cursor_visible != Some(true) {
                stdout.write_all(tipple_term::SHOW_CURSOR.as_bytes())?;
            }
        } else if self.last_cursor_visible != Some(false) {
            stdout.write_all(tipple_term::HIDE_CURSOR.as_bytes())?;
        }
        stdout.flush()?;
        self.last_cursor = Some(self.cursor);
        self.last_cursor_visible = Some(self.cursor_visible);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_term::Style;

    #[test]
    fn converts_ratatui_colors_and_modifiers() {
        assert_eq!(convert_color(RatColor::Red), Color::Indexed(1));
        assert_eq!(convert_color(RatColor::Indexed(200)), Color::Indexed(200));
        assert_eq!(
            convert_color(RatColor::Rgb(1, 2, 3)),
            Color::Rgb(1, 2, 3)
        );
        let attrs = convert_modifiers(
            RatModifier::BOLD | RatModifier::UNDERLINED | RatModifier::REVERSED,
        );
        assert!(attrs.bold);
        assert!(attrs.underline);
        assert!(attrs.reverse);
        assert!(!attrs.italic);
        let cell = RatCell::new("x");
        let converted = convert_cell(&cell).unwrap();
        assert_eq!(converted.ch, 'x');
        assert_eq!(converted.fg, Color::Default);
    }

    #[test]
    fn converts_rgb_style() {
        let style = Style::default().fg(Color::Rgb(12, 34, 56));
        let cell = RatCell::new("a");
        let converted = convert_cell(&cell).unwrap();
        assert_eq!(style.fg, Color::Rgb(12, 34, 56));
        assert_eq!(converted.ch, 'a');
    }
}
