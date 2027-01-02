use tipple_term::{char_width, Attrs, Buffer, Cell, Color, DiffRenderer};

fn row_text(buffer: &Buffer, y: usize) -> String {
    (0..buffer.width())
        .map(|x| buffer.cell(x, y).map(|cell| cell.ch).unwrap_or(' '))
        .collect()
}

#[test]
fn first_render_clears_and_paints_cells_row_major() {
    let mut renderer = DiffRenderer::new();
    let mut buffer = Buffer::new(4, 2);
    buffer.set(0, 0, Cell::new('a'));
    buffer.set(1, 0, Cell::new('b'));
    buffer.set(3, 1, Cell::new('z'));
    let output = renderer.render(&buffer);
    assert!(output.starts_with("\x1b[2J\x1b[H"), "output: {output:?}");
    let mut visible = String::new();
    let mut chars = output.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&next) {
                        break;
                    }
                }
            } else {
                chars.next();
            }
            continue;
        }
        if !ch.is_control() {
            visible.push(ch);
        }
    }
    assert_eq!(visible, "ab     z", "row-major cells: {visible:?}");
    assert!(output.find('a').unwrap() < output.find('b').unwrap());
    assert!(output.contains('z'));
}

#[test]
fn unchanged_buffer_renders_nothing() {
    let mut renderer = DiffRenderer::new();
    let mut buffer = Buffer::new(5, 3);
    buffer.set(2, 1, Cell::new('x'));
    renderer.render(&buffer);
    assert_eq!(renderer.render(&buffer), "");
    buffer.set(2, 1, Cell::new('x'));
    assert_eq!(renderer.render(&buffer), "");
}

#[test]
fn changed_runs_emit_minimal_cursor_positioned_runs() {
    let mut renderer = DiffRenderer::new();
    let mut buffer = Buffer::new(8, 2);
    for x in 0..8 {
        buffer.set(x, 0, Cell::new('a'));
        buffer.set(x, 1, Cell::new('b'));
    }
    renderer.render(&buffer);
    buffer.set(1, 0, Cell::new('X'));
    buffer.set(2, 0, Cell::new('Y'));
    buffer.set(5, 1, Cell::new('Z'));
    let output = renderer.render(&buffer);
    assert_eq!(output, "\x1b[1;2HXY\x1b[2;6HZ");
}

#[test]
fn repaint_when_only_style_changes() {
    let mut renderer = DiffRenderer::new();
    let mut buffer = Buffer::new(3, 1);
    buffer.set(0, 0, Cell::new('s'));
    renderer.render(&buffer);
    buffer.set(0, 0, Cell::new('s').with_fg(Color::Indexed(4)));
    let output = renderer.render(&buffer);
    assert_eq!(output, "\x1b[1;1H\x1b[0;38;5;4ms");
}

#[test]
fn style_sequence_lists_every_attribute_and_color_kind() {
    let mut renderer = DiffRenderer::new();
    let mut buffer = Buffer::new(1, 1);
    let attrs = Attrs {
        bold: true,
        dim: true,
        italic: true,
        underline: true,
        blink: true,
        reverse: true,
        hidden: true,
        strikethrough: true,
    };
    buffer.set(
        0,
        0,
        Cell::new('S')
            .with_fg(Color::Rgb(10, 20, 30))
            .with_bg(Color::Indexed(200))
            .with_attrs(attrs),
    );
    let output = renderer.render(&buffer);
    assert!(
        output.contains("\x1b[0;1;2;3;4;5;7;8;9;38;2;10;20;30;48;5;200mS"),
        "output: {output:?}"
    );
}

#[test]
fn wide_characters_paint_once_and_skip_their_continuation_cell() {
    let mut renderer = DiffRenderer::new();
    let mut buffer = Buffer::new(6, 1);
    buffer.set(0, 0, Cell::new('漢'));
    buffer.set(2, 0, Cell::new('x'));
    assert_eq!(buffer.cell(1, 0).map(|cell| cell.width), Some(0));
    let output = renderer.render(&buffer);
    assert_eq!(output.matches('漢').count(), 1, "output: {output:?}");
    assert!(output.contains("漢x"));

    let mut diff = DiffRenderer::new();
    diff.render(&buffer);
    buffer.set(2, 0, Cell::new('y'));
    let update = diff.render(&buffer);
    assert_eq!(update, "\x1b[1;3Hy");
}

#[test]
fn resize_in_either_dimension_forces_a_full_redraw() {
    let mut renderer = DiffRenderer::new();
    let buffer = Buffer::new(4, 2);
    renderer.render(&buffer);
    let wider = renderer.render(&Buffer::new(5, 2));
    let taller = renderer.render(&Buffer::new(5, 3));
    assert!(wider.starts_with("\x1b[2J\x1b[H"));
    assert!(taller.starts_with("\x1b[2J\x1b[H"));
}

#[test]
fn reset_forces_the_next_render_to_redraw_everything() {
    let mut renderer = DiffRenderer::new();
    let mut buffer = Buffer::new(3, 1);
    buffer.set(0, 0, Cell::new('r').with_fg(Color::Indexed(2)));
    renderer.render(&buffer);
    renderer.reset();
    let output = renderer.render(&buffer);
    assert!(output.starts_with("\x1b[2J\x1b[H"));
    assert!(output.contains("38;5;2"));
    assert!(output.contains('r'));
}

struct Screen {
    width: usize,
    height: usize,
    cells: Vec<Cell>,
    cursor: (usize, usize),
    fg: Color,
    bg: Color,
    attrs: Attrs,
}

impl Screen {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            cells: vec![Cell::default(); width * height],
            cursor: (0, 0),
            fg: Color::Default,
            bg: Color::Default,
            attrs: Attrs::default(),
        }
    }

    fn apply(&mut self, output: &str) {
        let chars: Vec<char> = output.chars().collect();
        let mut index = 0;
        while index < chars.len() {
            if chars[index] != '\x1b' {
                let ch = chars[index];
                let width = char_width(ch).max(1);
                let (x, y) = self.cursor;
                if x < self.width && y < self.height {
                    let cell = Cell::new(ch)
                        .with_fg(self.fg)
                        .with_bg(self.bg)
                        .with_attrs(self.attrs);
                    self.cells[y * self.width + x] = cell;
                }
                let advanced = x + width;
                if advanced >= self.width {
                    self.cursor = (advanced - self.width, (y + 1).min(self.height));
                } else {
                    self.cursor = (advanced, y);
                }
                index += 1;
                continue;
            }
            index += 1;
            if index >= chars.len() || chars[index] != '[' {
                continue;
            }
            index += 1;
            let mut sequence = String::new();
            while index < chars.len()
                && chars[index] != 'm'
                && chars[index] != 'H'
                && chars[index] != 'J'
            {
                sequence.push(chars[index]);
                index += 1;
            }
            let terminator = if index < chars.len() {
                chars[index]
            } else {
                'm'
            };
            index += 1;
            match terminator {
                'J' => {
                    self.cells = vec![Cell::default(); self.width * self.height];
                    self.cursor = (0, 0);
                }
                'H' => {
                    let parts: Vec<&str> = sequence.split(';').collect();
                    let row = parts
                        .first()
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1);
                    let column = parts
                        .get(1)
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1);
                    self.cursor = (column.saturating_sub(1), row.saturating_sub(1));
                }
                'm' => self.apply_sgr(&sequence),
                _ => {}
            }
        }
    }

    fn apply_sgr(&mut self, sequence: &str) {
        let codes: Vec<u16> = sequence
            .split(';')
            .filter_map(|code| code.parse::<u16>().ok())
            .collect();
        let mut index = 0;
        while index < codes.len() {
            match codes[index] {
                0 => {
                    self.fg = Color::Default;
                    self.bg = Color::Default;
                    self.attrs = Attrs::default();
                }
                1 => self.attrs.bold = true,
                2 => self.attrs.dim = true,
                3 => self.attrs.italic = true,
                4 => self.attrs.underline = true,
                5 => self.attrs.blink = true,
                7 => self.attrs.reverse = true,
                8 => self.attrs.hidden = true,
                9 => self.attrs.strikethrough = true,
                38 | 48 => {
                    let foreground = codes[index] == 38;
                    if index + 1 < codes.len() && codes[index + 1] == 5 && index + 2 < codes.len() {
                        let color = Color::Indexed(codes[index + 2] as u8);
                        if foreground {
                            self.fg = color;
                        } else {
                            self.bg = color;
                        }
                        index += 2;
                    } else if index + 4 < codes.len() && codes[index + 1] == 2 {
                        let color = Color::Rgb(
                            codes[index + 2] as u8,
                            codes[index + 3] as u8,
                            codes[index + 4] as u8,
                        );
                        if foreground {
                            self.fg = color;
                        } else {
                            self.bg = color;
                        }
                        index += 4;
                    }
                }
                _ => {}
            }
            index += 1;
        }
    }

    fn mismatches(&self, buffer: &Buffer) -> Vec<String> {
        let mut problems = Vec::new();
        for y in 0..self.height {
            for x in 0..self.width {
                let expected = buffer.cell(x, y).unwrap_or_default();
                if expected.width == 0 {
                    continue;
                }
                let actual = self.cells[y * self.width + x];
                if actual.ch != expected.ch
                    || actual.fg != expected.fg
                    || actual.bg != expected.bg
                    || actual.attrs != expected.attrs
                {
                    problems.push(format!("({x},{y}) expected {expected:?} got {actual:?}"));
                }
            }
        }
        problems
    }
}

#[test]
fn randomized_edits_keep_the_terminal_in_sync_with_the_buffer() {
    let width = 12;
    let height = 5;
    let mut buffer = Buffer::new(width, height);
    let mut renderer = DiffRenderer::new();
    let mut screen = Screen::new(width, height);
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let palette = [
        Color::Default,
        Color::Indexed(1),
        Color::Indexed(42),
        Color::Rgb(200, 100, 50),
    ];
    let glyphs = ['a', 'b', 'c', ' ', '#', '好'];
    for step in 0..250 {
        let edits = (next() % 4) as usize + 1;
        for _ in 0..edits {
            let x = (next() as usize) % width;
            let y = (next() as usize) % height;
            let glyph = glyphs[(next() as usize) % glyphs.len()];
            let fg = palette[(next() as usize) % palette.len()];
            let bg = palette[(next() as usize) % palette.len()];
            let mut cell = Cell::new(glyph).with_fg(fg).with_bg(bg);
            if next() % 3 == 0 {
                cell = cell.with_attrs(Attrs {
                    bold: true,
                    underline: true,
                    ..Attrs::default()
                });
            }
            buffer.set(x, y, cell);
        }
        if step == 60 {
            renderer.reset();
        }
        let output = renderer.render(&buffer);
        screen.apply(&output);
        let problems = screen.mismatches(&buffer);
        assert!(
            problems.is_empty(),
            "step {step} desynced:\n{}\nrender: {output:?}",
            problems.join("\n")
        );
    }
}

#[test]
fn buffer_text_stays_consistent_after_random_edits() {
    let mut buffer = Buffer::new(6, 3);
    buffer.set(0, 0, Cell::new('h'));
    buffer.set(1, 0, Cell::new('i'));
    buffer.set(2, 1, Cell::new('!'));
    assert_eq!(row_text(&buffer, 0), "hi    ");
    assert_eq!(row_text(&buffer, 1), "  !   ");
    buffer.fill(Cell::new('.'));
    assert_eq!(row_text(&buffer, 0), "......");
    assert_eq!(row_text(&buffer, 2), "......");
}
