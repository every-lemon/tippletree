#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn area(&self) -> usize {
        self.width as usize * self.height as usize
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn inner(&self, margin: u16) -> Self {
        let width = self.width.saturating_sub(margin.saturating_mul(2));
        let height = self.height.saturating_sub(margin.saturating_mul(2));
        Self {
            x: self.x.saturating_add(margin),
            y: self.y.saturating_add(margin),
            width,
            height,
        }
    }

    pub fn inner_horizontal(&self, margin: u16) -> Self {
        Self {
            x: self.x.saturating_add(margin),
            y: self.y,
            width: self.width.saturating_sub(margin.saturating_mul(2)),
            height: self.height,
        }
    }

    pub fn inner_vertical(&self, margin: u16) -> Self {
        Self {
            x: self.x,
            y: self.y.saturating_add(margin),
            width: self.width,
            height: self.height.saturating_sub(margin.saturating_mul(2)),
        }
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.x.saturating_add(other.width)
            && other.x < self.x.saturating_add(self.width)
            && self.y < other.y.saturating_add(other.height)
            && other.y < self.y.saturating_add(self.height)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Constraint {
    Length(u16),
    Percentage(u16),
    Min(u16),
    Max(u16),
    Fill(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Layout {
    direction: Direction,
    constraints: Vec<Constraint>,
}

impl Layout {
    pub fn new(direction: Direction) -> Self {
        Self {
            direction,
            constraints: Vec::new(),
        }
    }

    pub fn horizontal<I: IntoIterator<Item = Constraint>>(constraints: I) -> Self {
        Self {
            direction: Direction::Horizontal,
            constraints: constraints.into_iter().collect(),
        }
    }

    pub fn vertical<I: IntoIterator<Item = Constraint>>(constraints: I) -> Self {
        Self {
            direction: Direction::Vertical,
            constraints: constraints.into_iter().collect(),
        }
    }

    pub fn constraints<I: IntoIterator<Item = Constraint>>(mut self, constraints: I) -> Self {
        self.constraints = constraints.into_iter().collect();
        self
    }

    pub fn areas<const N: usize>(&self, area: Rect) -> [Rect; N] {
        let chunks = self.split(area);
        let mut result = [Rect::default(); N];
        for (slot, chunk) in result.iter_mut().zip(chunks.into_iter()) {
            *slot = chunk;
        }
        result
    }

    pub fn split(&self, area: Rect) -> Vec<Rect> {
        let total = match self.direction {
            Direction::Horizontal => area.width as usize,
            Direction::Vertical => area.height as usize,
        };
        let mut sizes = vec![0usize; self.constraints.len()];
        let mut remaining = total;
        for (index, constraint) in self.constraints.iter().enumerate() {
            let size = match constraint {
                Constraint::Length(length) => (*length as usize).min(remaining),
                Constraint::Percentage(percent) => {
                    ((total * (*percent as usize).min(100)) / 100).min(remaining)
                }
                Constraint::Min(minimum) => (*minimum as usize).min(remaining),
                Constraint::Max(maximum) => (*maximum as usize).min(remaining),
                Constraint::Fill(_) => continue,
            };
            sizes[index] = size;
            remaining = remaining.saturating_sub(size);
        }
        let fill_total: usize = self
            .constraints
            .iter()
            .filter_map(|constraint| match constraint {
                Constraint::Fill(weight) => Some((*weight as usize).max(1)),
                _ => None,
            })
            .sum();
        if fill_total > 0 && remaining > 0 {
            let mut assigned = 0usize;
            let fill_indices: Vec<usize> = self
                .constraints
                .iter()
                .enumerate()
                .filter_map(|(index, constraint)| {
                    matches!(constraint, Constraint::Fill(_)).then_some(index)
                })
                .collect();
            for (position, index) in fill_indices.iter().enumerate() {
                let weight = match self.constraints[*index] {
                    Constraint::Fill(weight) => (weight as usize).max(1),
                    _ => 1,
                };
                let share = if position + 1 == fill_indices.len() {
                    remaining.saturating_sub(assigned)
                } else {
                    remaining * weight / fill_total
                };
                sizes[*index] = share;
                assigned += share;
            }
        }
        let mut offset = 0u16;
        let mut rects = Vec::with_capacity(sizes.len());
        for size in sizes {
            let size = size.min(u16::MAX as usize) as u16;
            let rect = match self.direction {
                Direction::Horizontal => Rect {
                    x: area.x.saturating_add(offset),
                    y: area.y,
                    width: size,
                    height: area.height,
                },
                Direction::Vertical => Rect {
                    x: area.x,
                    y: area.y.saturating_add(offset),
                    width: area.width,
                    height: size,
                },
            };
            rects.push(rect);
            offset = offset.saturating_add(size);
        }
        rects
    }
}

pub fn split_horizontal(area: Rect, constraints: &[Constraint]) -> Vec<Rect> {
    Layout::horizontal(constraints.to_vec()).split(area)
}

pub fn split_vertical(area: Rect, constraints: &[Constraint]) -> Vec<Rect> {
    Layout::vertical(constraints.to_vec()).split(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_lengths_percentages_and_fill() {
        let area = Rect::new(0, 0, 100, 20);
        let parts = split_horizontal(
            area,
            &[
                Constraint::Length(10),
                Constraint::Percentage(50),
                Constraint::Fill(1),
            ],
        );
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], Rect::new(0, 0, 10, 20));
        assert_eq!(parts[1], Rect::new(10, 0, 50, 20));
        assert_eq!(parts[2], Rect::new(60, 0, 40, 20));
    }

    #[test]
    fn fills_weighted_remaining_space() {
        let area = Rect::new(0, 0, 120, 1);
        let parts = split_horizontal(
            area,
            &[
                Constraint::Length(20),
                Constraint::Fill(1),
                Constraint::Fill(2),
            ],
        );
        assert_eq!(parts[0].width, 20);
        assert_eq!(parts[1].width, 33);
        assert_eq!(parts[2].width, 67);
    }

    #[test]
    fn min_and_max_constraints() {
        let area = Rect::new(0, 0, 30, 30);
        let parts = split_vertical(
            area,
            &[Constraint::Min(5), Constraint::Max(8), Constraint::Fill(1)],
        );
        assert_eq!(parts[0], Rect::new(0, 0, 30, 5));
        assert_eq!(parts[1], Rect::new(0, 5, 30, 8));
        assert_eq!(parts[2], Rect::new(0, 13, 30, 17));
    }

    #[test]
    fn nested_layouts_split_sub_rectangles() {
        let area = Rect::new(1, 1, 80, 24);
        let outer = Layout::vertical(vec![Constraint::Length(1), Constraint::Fill(1)]).split(area);
        let inner =
            Layout::horizontal(vec![Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(outer[1]);
        assert_eq!(outer[0], Rect::new(1, 1, 80, 1));
        assert_eq!(inner[0], Rect::new(1, 2, 40, 23));
        assert_eq!(inner[1], Rect::new(41, 2, 40, 23));
    }
}
