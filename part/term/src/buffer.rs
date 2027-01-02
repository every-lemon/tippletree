#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Attrs {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub blink: bool,
    pub reverse: bool,
    pub hidden: bool,
    pub strikethrough: bool,
}

impl Attrs {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

pub fn char_width(ch: char) -> usize {
    let code = ch as u32;
    if ch.is_control()
        || (0x0300..=0x036f).contains(&code)
        || (0x0483..=0x0489).contains(&code)
        || (0x0591..=0x05bd).contains(&code)
        || code == 0x05bf
        || (0x05c1..=0x05c2).contains(&code)
        || (0x05c4..=0x05c5).contains(&code)
        || code == 0x05c7
        || (0x0610..=0x061a).contains(&code)
        || (0x064b..=0x065f).contains(&code)
        || code == 0x0670
        || (0x06d6..=0x06dc).contains(&code)
        || (0x06df..=0x06e4).contains(&code)
        || (0x06e7..=0x06e8).contains(&code)
        || (0x06ea..=0x06ed).contains(&code)
        || code == 0x0711
        || (0x0730..=0x074a).contains(&code)
        || (0x07a6..=0x07b0).contains(&code)
        || (0x0900..=0x0902).contains(&code)
        || code == 0x093a
        || code == 0x093c
        || (0x0941..=0x0948).contains(&code)
        || code == 0x094d
        || (0x0951..=0x0957).contains(&code)
        || (0x0962..=0x0963).contains(&code)
        || code == 0x0e31
        || (0x0e34..=0x0e3a).contains(&code)
        || (0x0e47..=0x0e4e).contains(&code)
        || (0x1ab0..=0x1aff).contains(&code)
        || (0x1dc0..=0x1dff).contains(&code)
        || (0x200b..=0x200f).contains(&code)
        || (0x20d0..=0x20ff).contains(&code)
        || (0x3099..=0x309a).contains(&code)
        || (0xfe00..=0xfe0f).contains(&code)
        || (0xfe20..=0xfe2f).contains(&code)
        || code == 0xfeff
        || (0x1f3fb..=0x1f3ff).contains(&code)
        || code == 0xe0001
        || (0xe0020..=0xe007f).contains(&code)
        || (0xe0100..=0xe01ef).contains(&code)
    {
        return 0;
    }
    if (0x1100..=0x115f).contains(&code)
        || (0x2329..=0x232a).contains(&code)
        || (0x2e80..=0xa4cf).contains(&code)
        || (0xac00..=0xd7a3).contains(&code)
        || (0xf900..=0xfaff).contains(&code)
        || (0xfe10..=0xfe19).contains(&code)
        || (0xfe30..=0xfe6f).contains(&code)
        || (0xff00..=0xff60).contains(&code)
        || (0xffe0..=0xffe6).contains(&code)
        || (0x1f300..=0x1faff).contains(&code)
        || (0x20000..=0x3fffd).contains(&code)
    {
        return 2;
    }
    1
}

pub const MAX_COMBINING: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub attrs: Attrs,
    pub width: u8,
    pub combining: [char; MAX_COMBINING],
    pub combining_len: u8,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: Color::Default,
            bg: Color::Default,
            attrs: Attrs::default(),
            width: 1,
            combining: ['\0'; MAX_COMBINING],
            combining_len: 0,
        }
    }
}

impl Cell {
    pub fn new(ch: char) -> Self {
        Self {
            ch,
            width: char_width(ch).max(1) as u8,
            ..Self::default()
        }
    }

    fn continuation(&self) -> Self {
        Self {
            ch: ' ',
            fg: self.fg,
            bg: self.bg,
            attrs: self.attrs,
            width: 0,
            ..Self::default()
        }
    }

    pub fn combining(&self) -> &[char] {
        let len = (self.combining_len as usize).min(MAX_COMBINING);
        &self.combining[..len]
    }

    pub fn push_combining(&mut self, ch: char) -> bool {
        let len = self.combining_len as usize;
        if len >= MAX_COMBINING {
            return false;
        }
        self.combining[len] = ch;
        self.combining_len = (len + 1) as u8;
        true
    }

    pub fn with_fg(mut self, fg: Color) -> Self {
        self.fg = fg;
        self
    }

    pub fn with_bg(mut self, bg: Color) -> Self {
        self.bg = bg;
        self
    }

    pub fn with_attrs(mut self, attrs: Attrs) -> Self {
        self.attrs = attrs;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyRegion {
    pub left: u16,
    pub top: u16,
    pub right: u16,
    pub bottom: u16,
}

impl DirtyRegion {
    pub fn width(&self) -> u16 {
        self.right.saturating_sub(self.left)
    }

    pub fn height(&self) -> u16 {
        self.bottom.saturating_sub(self.top)
    }

    pub fn is_empty(&self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    fn include(&mut self, x: u16, y: u16) {
        self.left = self.left.min(x);
        self.top = self.top.min(y);
        self.right = self.right.max(x.saturating_add(1));
        self.bottom = self.bottom.max(y.saturating_add(1));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Buffer {
    width: usize,
    height: usize,
    cells: Vec<Cell>,
    dirty: Option<DirtyRegion>,
}

impl Buffer {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            cells: vec![Cell::default(); width.saturating_mul(height)],
            dirty: Some(DirtyRegion {
                left: 0,
                top: 0,
                right: width.min(u16::MAX as usize) as u16,
                bottom: height.min(u16::MAX as usize) as u16,
            }),
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    pub fn cell(&self, x: usize, y: usize) -> Option<Cell> {
        if x >= self.width || y >= self.height {
            return None;
        }
        self.cells.get(y * self.width + x).copied()
    }

    pub fn cell_mut(&mut self, x: usize, y: usize) -> Option<&mut Cell> {
        if x >= self.width || y >= self.height {
            return None;
        }
        self.cells.get_mut(y * self.width + x)
    }

    pub fn set(&mut self, x: usize, y: usize, mut cell: Cell) -> bool {
        if x >= self.width || y >= self.height || cell.width == 0 {
            return false;
        }
        if cell.width as usize > self.width - x {
            cell.width = 1;
        }
        let mut changed = false;
        let current = self.cell(x, y);
        if current.map(|cell| cell.width) == Some(2) && x + 1 < self.width {
            changed |= self.set_raw(x + 1, y, Cell::default());
        }
        if current.map(|cell| cell.width) == Some(0) && x > 0 {
            changed |= self.set_raw(x - 1, y, Cell::default());
        }
        changed |= self.set_raw(x, y, cell);
        if cell.width == 2 && x + 1 < self.width {
            if self.cells[y * self.width + x + 1].width == 2 && x + 2 < self.width {
                changed |= self.set_raw(x + 2, y, Cell::default());
            }
            changed |= self.set_raw(x + 1, y, cell.continuation());
        }
        changed
    }

    fn set_raw(&mut self, x: usize, y: usize, cell: Cell) -> bool {
        let index = y * self.width + x;
        if self.cells.get(index) == Some(&cell) {
            return false;
        }
        if let Some(slot) = self.cells.get_mut(index) {
            *slot = cell;
        } else {
            return false;
        }
        self.mark_dirty(x, y);
        true
    }

    pub fn fill(&mut self, cell: Cell) -> usize {
        let mut changed = 0;
        for y in 0..self.height {
            for x in 0..self.width {
                if self.set(x, y, cell) {
                    changed += 1;
                }
            }
        }
        changed
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        if width == self.width && height == self.height {
            return;
        }
        let mut next = vec![Cell::default(); width.saturating_mul(height)];
        for y in 0..height.min(self.height) {
            let copy_width = width.min(self.width);
            for x in 0..copy_width {
                if let (Some(cell), Some(slot)) = (
                    self.cells.get(y * self.width + x),
                    next.get_mut(y * width + x),
                ) {
                    *slot = *cell;
                }
            }
            if width > 0 && copy_width == width {
                if let Some(slot) = next.get_mut(y * width + width - 1) {
                    if slot.width == 2 {
                        *slot = Cell::default();
                    }
                }
            }
        }
        self.width = width;
        self.height = height;
        self.cells = next;
        self.dirty = Some(DirtyRegion {
            left: 0,
            top: 0,
            right: width.min(u16::MAX as usize) as u16,
            bottom: height.min(u16::MAX as usize) as u16,
        });
    }

    pub fn dirty(&self) -> Option<DirtyRegion> {
        self.dirty.filter(|region| !region.is_empty())
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = None;
    }

    fn mark_dirty(&mut self, x: usize, y: usize) {
        let x = x.min(u16::MAX as usize) as u16;
        let y = y.min(u16::MAX as usize) as u16;
        match &mut self.dirty {
            Some(region) => region.include(x, y),
            None => {
                self.dirty = Some(DirtyRegion {
                    left: x,
                    top: y,
                    right: x.saturating_add(1),
                    bottom: y.saturating_add(1),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_dirty_regions_for_updates() {
        let mut buffer = Buffer::new(10, 5);
        buffer.clear_dirty();
        assert!(buffer.dirty().is_none());
        assert!(buffer.set(3, 2, Cell::new('x')));
        assert!(!buffer.set(3, 2, Cell::new('x')));
        assert!(buffer.set(6, 4, Cell::new('y')));
        assert_eq!(
            buffer.dirty(),
            Some(DirtyRegion {
                left: 3,
                top: 2,
                right: 7,
                bottom: 5,
            })
        );
        buffer.clear_dirty();
        assert!(buffer.dirty().is_none());
    }

    #[test]
    fn resize_preserves_overlap_and_marks_dirty() {
        let mut buffer = Buffer::new(3, 2);
        buffer.set(1, 1, Cell::new('z'));
        buffer.clear_dirty();
        buffer.resize(2, 3);
        assert_eq!(buffer.width(), 2);
        assert_eq!(buffer.height(), 3);
        assert_eq!(buffer.cell(1, 1).unwrap().ch, 'z');
        assert_eq!(buffer.cell(2, 1), None);
        assert!(buffer.dirty().is_some());
    }

    #[test]
    fn char_width_counts_emoji_modifiers_and_marks_as_zero() {
        assert_eq!(char_width('\u{1f3fd}'), 0);
        assert_eq!(char_width('\u{fe0f}'), 0);
        assert_eq!(char_width('\u{0301}'), 0);
        assert_eq!(char_width('\u{05bf}'), 0);
        assert_eq!(char_width('👍'), 2);
        let width: usize = "👍🏽".chars().map(char_width).sum();
        assert_eq!(width, 2);
        let accent: usize = "e\u{0301}".chars().map(char_width).sum();
        assert_eq!(accent, 1);
    }

    #[test]
    fn wide_char_overwrite_clears_the_orphaned_continuation() {
        let mut buffer = Buffer::new(6, 1);
        buffer.set(0, 0, Cell::new('界'));
        buffer.set(2, 0, Cell::new('界'));
        assert_eq!(buffer.cell(3, 0).unwrap().width, 0);
        buffer.set(1, 0, Cell::new('漢'));
        assert_eq!(buffer.cell(0, 0).unwrap().ch, ' ');
        assert_eq!(buffer.cell(1, 0).unwrap().ch, '漢');
        assert_eq!(buffer.cell(2, 0).unwrap().width, 0);
        assert_eq!(buffer.cell(3, 0).unwrap().width, 1);
        assert_eq!(buffer.cell(3, 0).unwrap().ch, ' ');
    }

    #[test]
    fn resize_truncating_a_wide_char_leaves_a_blank_cell() {
        let mut buffer = Buffer::new(4, 1);
        buffer.set(2, 0, Cell::new('界'));
        assert_eq!(buffer.cell(3, 0).unwrap().width, 0);
        buffer.resize(3, 1);
        let cell = buffer.cell(2, 0).unwrap();
        assert_eq!(cell.ch, ' ');
        assert_eq!(cell.width, 1);
    }
}
