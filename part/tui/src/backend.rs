use std::io::{self, Write};

use tipple_term::{Buffer, Cell, DiffRenderer, ImageProtocol};

use crate::canvas::Frame;
use crate::state::ImagePlacement;

pub struct TermBackend {
    buffer: Buffer,
    renderer: DiffRenderer,
    size: (u16, u16),
    protocol: ImageProtocol,
    cursor: Option<(u16, u16)>,
    graphics_key: Option<String>,
    graphics_rect: Option<(u16, u16, u16, u16)>,
}

impl TermBackend {
    pub fn new() -> io::Result<Self> {
        Self::with_protocol(ImageProtocol::detect())
    }

    pub fn with_protocol(protocol: ImageProtocol) -> io::Result<Self> {
        let size = tipple_term::terminal_size().unwrap_or((80, 24));
        Ok(Self {
            buffer: Buffer::new(size.0 as usize, size.1 as usize),
            renderer: DiffRenderer::new(),
            size,
            protocol,
            cursor: None,
            graphics_key: None,
            graphics_rect: None,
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
        self.graphics_key = None;
        self.graphics_rect = None;
        let mut stdout = io::stdout();
        stdout.write_all(b"\x1b[2J\x1b[H")?;
        stdout.flush()
    }

    pub fn draw<F: FnOnce(&mut Frame)>(&mut self, draw: F) -> io::Result<()> {
        self.refresh_size();
        let cursor = render_frame(&mut self.buffer, draw);
        self.cursor = cursor;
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

    pub fn sync_graphics(&mut self, placement: Option<&ImagePlacement>) -> io::Result<()> {
        let key = placement.map(|p| format!("{}|{}|{}|{}|{}", p.path, p.x, p.y, p.cols, p.rows));
        if key == self.graphics_key {
            return Ok(());
        }
        let mut out = String::new();
        if let Some((x, y, cols, rows)) = self.graphics_rect.take() {
            if self.protocol == ImageProtocol::Kitty {
                out.push_str(&tipple_term::kitty_delete(tipple_term::IMAGE_ID));
            }
            for row in 0..rows {
                out.push_str(&format!(
                    "\x1b[{};{}H{}",
                    y.saturating_add(row).saturating_add(1),
                    x.saturating_add(1),
                    " ".repeat(cols as usize)
                ));
            }
        }
        if let Some(placement) = placement {
            if self.protocol != ImageProtocol::Off {
                if let Ok(bytes) = std::fs::read(&placement.path) {
                    if let Some(sequence) = tipple_term::render_image(
                        self.protocol,
                        &bytes,
                        placement.cols,
                        placement.rows,
                        tipple_term::IMAGE_ID,
                    ) {
                        out.push_str(&format!(
                            "\x1b[{};{}H{}",
                            placement.y.saturating_add(1),
                            placement.x.saturating_add(1),
                            sequence
                        ));
                        self.graphics_rect =
                            Some((placement.x, placement.y, placement.cols, placement.rows));
                    }
                }
            }
        }
        self.graphics_key = key;
        if out.is_empty() {
            return Ok(());
        }
        match self.cursor {
            Some((x, y)) => {
                out.push_str(&format!(
                    "\x1b[{};{}H{}",
                    y.saturating_add(1),
                    x.saturating_add(1),
                    tipple_term::SHOW_CURSOR
                ));
            }
            None => out.push_str(tipple_term::HIDE_CURSOR),
        }
        let mut stdout = io::stdout();
        stdout.write_all(out.as_bytes())?;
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
