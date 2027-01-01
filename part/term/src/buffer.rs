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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub attrs: Attrs,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: Color::Default,
            bg: Color::Default,
            attrs: Attrs::default(),
        }
    }
}

impl Cell {
    pub fn new(ch: char) -> Self {
        Self {
            ch,
            ..Self::default()
        }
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

    pub fn set(&mut self, x: usize, y: usize, cell: Cell) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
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
            for x in 0..width.min(self.width) {
                if let (Some(cell), Some(slot)) = (
                    self.cells.get(y * self.width + x),
                    next.get_mut(y * width + x),
                ) {
                    *slot = *cell;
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
}
