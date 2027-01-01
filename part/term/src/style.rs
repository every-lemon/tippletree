use crate::buffer::{char_width, Attrs, Color};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifier(u16);

impl Modifier {
    pub const BOLD: Self = Self(1 << 0);
    pub const DIM: Self = Self(1 << 1);
    pub const ITALIC: Self = Self(1 << 2);
    pub const UNDERLINED: Self = Self(1 << 3);
    pub const SLOW_BLINK: Self = Self(1 << 4);
    pub const REVERSED: Self = Self(1 << 5);
    pub const HIDDEN: Self = Self(1 << 6);
    pub const CROSSED_OUT: Self = Self(1 << 7);

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for Modifier {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub attrs: Attrs,
}

impl Style {
    pub fn fg(mut self, color: Color) -> Self {
        self.fg = color;
        self
    }

    pub fn bg(mut self, color: Color) -> Self {
        self.bg = color;
        self
    }

    pub fn bold(mut self) -> Self {
        self.attrs.bold = true;
        self
    }

    pub fn dim(mut self) -> Self {
        self.attrs.dim = true;
        self
    }

    pub fn italic(mut self) -> Self {
        self.attrs.italic = true;
        self
    }

    pub fn underline(mut self) -> Self {
        self.attrs.underline = true;
        self
    }

    pub fn reverse(mut self) -> Self {
        self.attrs.reverse = true;
        self
    }

    pub fn add_modifier(mut self, modifier: Modifier) -> Self {
        self.attrs.bold |= modifier.contains(Modifier::BOLD);
        self.attrs.dim |= modifier.contains(Modifier::DIM);
        self.attrs.italic |= modifier.contains(Modifier::ITALIC);
        self.attrs.underline |= modifier.contains(Modifier::UNDERLINED);
        self.attrs.blink |= modifier.contains(Modifier::SLOW_BLINK);
        self.attrs.reverse |= modifier.contains(Modifier::REVERSED);
        self.attrs.hidden |= modifier.contains(Modifier::HIDDEN);
        self.attrs.strikethrough |= modifier.contains(Modifier::CROSSED_OUT);
        self
    }

    pub fn merge(mut self, other: Style) -> Self {
        if other.fg != Color::Default {
            self.fg = other.fg;
        }
        if other.bg != Color::Default {
            self.bg = other.bg;
        }
        self.attrs.bold |= other.attrs.bold;
        self.attrs.dim |= other.attrs.dim;
        self.attrs.italic |= other.attrs.italic;
        self.attrs.underline |= other.attrs.underline;
        self.attrs.blink |= other.attrs.blink;
        self.attrs.reverse |= other.attrs.reverse;
        self.attrs.hidden |= other.attrs.hidden;
        self.attrs.strikethrough |= other.attrs.strikethrough;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Span {
    pub content: String,
    pub style: Style,
}

impl Span {
    pub fn raw(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            style: Style::default(),
        }
    }

    pub fn styled(content: impl Into<String>, style: Style) -> Self {
        Self {
            content: content.into(),
            style,
        }
    }

    pub fn width(&self) -> usize {
        self.content.chars().map(char_width).sum()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Line {
    pub spans: Vec<Span>,
}

impl Line {
    pub fn new(spans: Vec<Span>) -> Self {
        Self {
            spans: merge_spans(spans),
        }
    }

    pub fn raw(text: impl Into<String>) -> Self {
        let text = text.into();
        if text.is_empty() {
            Self::default()
        } else {
            Self {
                spans: vec![Span::raw(text)],
            }
        }
    }

    pub fn from_spans(spans: Vec<Span>) -> Self {
        Self::new(spans)
    }

    pub fn style(mut self, style: Style) -> Self {
        for span in &mut self.spans {
            span.style = style.merge(span.style);
        }
        self
    }

    pub fn text(&self) -> String {
        self.spans
            .iter()
            .map(|span| span.content.as_str())
            .collect()
    }

    pub fn width(&self) -> usize {
        self.spans.iter().map(Span::width).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }
}

impl From<&str> for Line {
    fn from(value: &str) -> Self {
        Self::raw(value)
    }
}

impl From<String> for Line {
    fn from(value: String) -> Self {
        Self::raw(value)
    }
}

impl From<Span> for Line {
    fn from(value: Span) -> Self {
        Self::new(vec![value])
    }
}

impl From<Vec<Span>> for Line {
    fn from(value: Vec<Span>) -> Self {
        Self::new(value)
    }
}

pub fn merge_spans(spans: Vec<Span>) -> Vec<Span> {
    let mut merged: Vec<Span> = Vec::new();
    for span in spans {
        if span.content.is_empty() {
            continue;
        }
        if let Some(last) = merged.last_mut() {
            if last.style == span.style {
                last.content.push_str(&span.content);
                continue;
            }
        }
        merged.push(span);
    }
    merged
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Alignment {
    #[default]
    Left,
    Center,
    Right,
}

impl Alignment {
    pub fn offset(&self, line_width: usize, area_width: usize) -> usize {
        if line_width >= area_width {
            return 0;
        }
        match self {
            Self::Left => 0,
            Self::Center => (area_width - line_width) / 2,
            Self::Right => area_width - line_width,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_flags_combine_and_report_containment() {
        let combined = Modifier::BOLD | Modifier::ITALIC;
        assert!(combined.contains(Modifier::BOLD));
        assert!(combined.contains(Modifier::ITALIC));
        assert!(!combined.contains(Modifier::UNDERLINED));
        assert!(!Modifier::default().contains(Modifier::BOLD));
        assert!(combined.contains(Modifier::default()));
        let all = Modifier::BOLD
            | Modifier::DIM
            | Modifier::ITALIC
            | Modifier::UNDERLINED
            | Modifier::SLOW_BLINK
            | Modifier::REVERSED
            | Modifier::HIDDEN
            | Modifier::CROSSED_OUT;
        for flag in [
            Modifier::BOLD,
            Modifier::DIM,
            Modifier::ITALIC,
            Modifier::UNDERLINED,
            Modifier::SLOW_BLINK,
            Modifier::REVERSED,
            Modifier::HIDDEN,
            Modifier::CROSSED_OUT,
        ] {
            assert!(all.contains(flag));
        }
    }

    #[test]
    fn style_builders_and_merge_compose_attributes() {
        let style = Style::default()
            .fg(Color::Indexed(1))
            .bg(Color::Rgb(2, 3, 4))
            .bold()
            .dim()
            .italic()
            .underline()
            .reverse();
        assert_eq!(style.fg, Color::Indexed(1));
        assert_eq!(style.bg, Color::Rgb(2, 3, 4));
        assert!(style.attrs.bold);
        assert!(style.attrs.dim);
        assert!(style.attrs.italic);
        assert!(style.attrs.underline);
        assert!(style.attrs.reverse);
        assert!(!style.attrs.blink);
        assert!(!style.attrs.hidden);
        assert!(!style.attrs.strikethrough);

        let modifier =
            style.add_modifier(Modifier::SLOW_BLINK | Modifier::HIDDEN | Modifier::CROSSED_OUT);
        assert!(modifier.attrs.blink);
        assert!(modifier.attrs.hidden);
        assert!(modifier.attrs.strikethrough);
        assert!(modifier.attrs.bold);

        let merged = Style::default()
            .fg(Color::Indexed(9))
            .bold()
            .merge(Style::default().bg(Color::Indexed(2)).italic());
        assert_eq!(merged.fg, Color::Indexed(9));
        assert_eq!(merged.bg, Color::Indexed(2));
        assert!(merged.attrs.bold);
        assert!(merged.attrs.italic);
        let preserved = style.merge(Style::default().underline());
        assert_eq!(preserved.fg, Color::Indexed(1));
        assert_eq!(preserved.bg, Color::Rgb(2, 3, 4));
        assert!(preserved.attrs.underline);
    }

    #[test]
    fn spans_and_lines_measure_text_width() {
        assert_eq!(Span::raw("abc").width(), 3);
        assert_eq!(Span::raw("").width(), 0);
        assert_eq!(Span::raw("a中b").width(), 4);
        assert_eq!(Span::styled("hi", Style::default().bold()).width(), 2);
        assert!(Line::raw("").is_empty());
        assert_eq!(Line::raw("").width(), 0);
        assert_eq!(Line::raw("").text(), "");
        let line = Line::raw("hello");
        assert_eq!(line.text(), "hello");
        assert_eq!(line.width(), 5);
        assert!(!line.is_empty());
        assert_eq!(Line::from("text").text(), "text");
        assert_eq!(Line::from(String::from("owned")).text(), "owned");
        assert_eq!(Line::from(Span::raw("span")).text(), "span");
    }

    #[test]
    fn lines_merge_adjacent_spans_and_apply_style_overlays() {
        let bold = Style::default().bold();
        let red = Style::default().fg(Color::Indexed(1));
        let merged = Line::new(vec![
            Span::styled("he", bold),
            Span::styled("llo", bold),
            Span::raw(""),
            Span::styled(" world", red),
        ]);
        assert_eq!(merged.spans.len(), 2);
        assert_eq!(merged.spans[0].content, "hello");
        assert_eq!(merged.spans[1].content, " world");
        assert_eq!(merged.text(), "hello world");

        let styled = merged.clone().style(red);
        assert_eq!(styled.spans[0].style.fg, Color::Indexed(1));
        assert!(styled.spans[0].style.attrs.bold);
        assert_eq!(styled.spans[1].style.fg, Color::Indexed(1));
        let unified = merge_spans(vec![
            Span::raw("a"),
            Span::raw("b"),
            Span::styled("c", bold),
            Span::styled("d", bold),
        ]);
        assert_eq!(unified.len(), 2);
        assert_eq!(unified[0].content, "ab");
        assert_eq!(unified[1].content, "cd");
        assert!(merge_spans(vec![Span::raw(""), Span::raw("")]).is_empty());
    }

    #[test]
    fn alignment_offsets_center_and_right_within_area() {
        assert_eq!(Alignment::Left.offset(4, 10), 0);
        assert_eq!(Alignment::Center.offset(4, 10), 3);
        assert_eq!(Alignment::Center.offset(3, 10), 3);
        assert_eq!(Alignment::Right.offset(4, 10), 6);
        assert_eq!(Alignment::Left.offset(10, 10), 0);
        assert_eq!(Alignment::Center.offset(12, 10), 0);
        assert_eq!(Alignment::Right.offset(11, 10), 0);
    }
}
