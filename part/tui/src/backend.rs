use std::io::{self, Write};

use tipple_term::{Buffer, Cell, DiffRenderer};

use crate::canvas::Frame;

pub struct TermBackend {
    buffer: Buffer,
    renderer: DiffRenderer,
    size: (u16, u16),
}

impl TermBackend {
    pub fn new() -> io::Result<Self> {
        let size = tipple_term::terminal_size().unwrap_or((80, 24));
        Ok(Self {
            buffer: Buffer::new(size.0 as usize, size.1 as usize),
            renderer: DiffRenderer::new(),
            size,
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

    pub fn clear(&mut self) -> io::Result<()> {
        self.refresh_size();
        self.buffer.fill(Cell::default());
        self.renderer.reset();
        let mut stdout = io::stdout();
        stdout.write_all(b"\x1b[2J\x1b[H")?;
        stdout.flush()
    }

    pub fn draw<F: FnOnce(&mut Frame)>(&mut self, draw: F) -> io::Result<()> {
        self.refresh_size();
        let cursor = render_frame(&mut self.buffer, draw);
        let output = self.renderer.render(&self.buffer);
        let mut stdout = io::stdout();
        stdout.write_all(output.as_bytes())?;
        match cursor {
            Some((x, y)) => {
                write!(
                    stdout,
                    "\x1b[{};{}H",
                    y.saturating_add(1),
                    x.saturating_add(1)
                )?;
                stdout.write_all(tipple_term::SHOW_CURSOR.as_bytes())?;
            }
            None => stdout.write_all(tipple_term::HIDE_CURSOR.as_bytes())?,
        }
        stdout.flush()
    }
}

fn render_frame<F: FnOnce(&mut Frame)>(buffer: &mut Buffer, draw: F) -> Option<(u16, u16)> {
    buffer.fill(Cell::default());
    let mut frame = Frame::new(buffer);
    draw(&mut frame);
    frame.cursor_position()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{Paragraph, Rect};

    #[test]
    fn render_frame_clears_stale_cells() {
        let mut buffer = Buffer::new(8, 3);
        buffer.fill(Cell::new('x'));
        render_frame(&mut buffer, |frame| {
            frame.render_widget(Paragraph::new("ok"), Rect::new(0, 0, 2, 1));
        });
        assert_eq!(buffer.cell(0, 0).unwrap().ch, 'o');
        assert_eq!(buffer.cell(7, 2).unwrap().ch, ' ');
        assert_eq!(buffer.cell(4, 1).unwrap().ch, ' ');
    }
}
