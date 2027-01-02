use crate::buffer::{Attrs, Buffer, Cell, Color};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Style {
    fg: Color,
    bg: Color,
    attrs: Attrs,
}

impl From<&Cell> for Style {
    fn from(cell: &Cell) -> Self {
        Self {
            fg: cell.fg,
            bg: cell.bg,
            attrs: cell.attrs,
        }
    }
}

fn style_sequence(style: Style) -> String {
    let mut codes = vec!["0".to_string()];
    if style.attrs.bold {
        codes.push("1".to_string());
    }
    if style.attrs.dim {
        codes.push("2".to_string());
    }
    if style.attrs.italic {
        codes.push("3".to_string());
    }
    if style.attrs.underline {
        codes.push("4".to_string());
    }
    if style.attrs.blink {
        codes.push("5".to_string());
    }
    if style.attrs.reverse {
        codes.push("7".to_string());
    }
    if style.attrs.hidden {
        codes.push("8".to_string());
    }
    if style.attrs.strikethrough {
        codes.push("9".to_string());
    }
    match style.fg {
        Color::Default => {}
        Color::Indexed(index) => codes.push(format!("38;5;{index}")),
        Color::Rgb(red, green, blue) => codes.push(format!("38;2;{red};{green};{blue}")),
    }
    match style.bg {
        Color::Default => {}
        Color::Indexed(index) => codes.push(format!("48;5;{index}")),
        Color::Rgb(red, green, blue) => codes.push(format!("48;2;{red};{green};{blue}")),
    }
    format!("\x1b[{}m", codes.join(";"))
}

pub struct DiffRenderer {
    previous: Option<Buffer>,
    style: Style,
}

impl Default for DiffRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl DiffRenderer {
    pub fn new() -> Self {
        Self {
            previous: None,
            style: Style::default(),
        }
    }

    pub fn reset(&mut self) {
        self.previous = None;
        self.style = Style::default();
    }

    pub fn render(&mut self, next: &Buffer) -> String {
        let mut output = String::new();
        let full_redraw = match &self.previous {
            Some(previous) => {
                previous.width() != next.width() || previous.height() != next.height()
            }
            None => true,
        };
        if full_redraw {
            output.push_str("\x1b[2J\x1b[H\x1b[0m");
            self.style = Style::default();
            for y in 0..next.height() {
                for x in 0..next.width() {
                    if let Some(cell) = next.cell(x, y) {
                        if cell.width == 0 {
                            continue;
                        }
                        let style = Style::from(&cell);
                        if style != self.style {
                            output.push_str(&style_sequence(style));
                            self.style = style;
                        }
                        output.push(cell.ch);
                        for mark in cell.combining() {
                            output.push(*mark);
                        }
                    }
                }
            }
        } else if let Some(previous) = &self.previous {
            for y in 0..next.height() {
                let mut x = 0;
                while x < next.width() {
                    if previous.cell(x, y) == next.cell(x, y) {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    while x < next.width() && previous.cell(x, y) != next.cell(x, y) {
                        x += 1;
                    }
                    output.push_str(&format!("\x1b[{};{}H", y + 1, start + 1));
                    for column in start..x {
                        if let Some(cell) = next.cell(column, y) {
                            if cell.width == 0 {
                                continue;
                            }
                            let style = Style::from(&cell);
                            if style != self.style {
                                output.push_str(&style_sequence(style));
                                self.style = style;
                            }
                            output.push(cell.ch);
                            for mark in cell.combining() {
                                output.push(*mark);
                            }
                        }
                    }
                }
            }
        }
        self.previous = Some(next.clone());
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_emits_only_changed_cells() {
        let mut renderer = DiffRenderer::new();
        let mut buffer = Buffer::new(10, 2);
        buffer.set(0, 0, Cell::new('A'));
        buffer.set(9, 1, Cell::new('Z'));
        let first = renderer.render(&buffer);
        assert!(first.contains('A'));
        assert!(first.contains('Z'));
        buffer.set(0, 0, Cell::new('B'));
        let second = renderer.render(&buffer);
        assert!(second.contains('B'));
        assert!(!second.contains('A'));
        assert!(!second.contains('Z'));
        assert_eq!(second, "\x1b[1;1HB");
    }

    #[test]
    fn diff_updates_style_and_dirty_cells() {
        let mut renderer = DiffRenderer::new();
        let mut buffer = Buffer::new(4, 1);
        buffer.set(0, 0, Cell::new('x').with_fg(Color::Indexed(2)));
        renderer.render(&buffer);
        buffer.set(1, 0, Cell::new('y').with_fg(Color::Rgb(1, 2, 3)));
        let update = renderer.render(&buffer);
        assert!(update.contains("38;2;1;2;3"));
        assert!(update.contains('y'));
        assert!(!update.contains('x'));
    }

    #[test]
    fn resize_forces_full_redraw() {
        let mut renderer = DiffRenderer::new();
        let buffer = Buffer::new(2, 1);
        renderer.render(&buffer);
        let resized = Buffer::new(3, 1);
        let output = renderer.render(&resized);
        assert!(output.starts_with("\x1b[2J\x1b[H"));
    }

    #[test]
    fn full_redraw_resets_terminal_style_after_a_styled_frame() {
        let mut renderer = DiffRenderer::new();
        let mut buffer = Buffer::new(2, 1);
        buffer.set(0, 0, Cell::new('x').with_fg(Color::Indexed(2)));
        let first = renderer.render(&buffer);
        assert!(first.contains("38;5;2"));
        let resized = Buffer::new(3, 1);
        let output = renderer.render(&resized);
        assert!(output.starts_with("\x1b[2J\x1b[H\x1b[0m"));
        assert!(!output.contains("38;5;2"));
    }
}
