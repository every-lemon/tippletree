use ratatui::style::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub name: &'static str,
    pub accent: Color,
    pub shimmer_base: Color,
    pub shimmer_peak: Color,
    pub background: Color,
    pub foreground: Color,
    pub muted: Color,
    pub error: Color,
    pub warning: Color,
    pub success: Color,
    pub code_bg: Color,
    pub code_fg: Color,
    pub user: Color,
    pub tool: Color,
    pub reasoning: Color,
    pub selected_bg: Color,
    pub selected_fg: Color,
}

pub const THEMES: [Theme; 5] = [
    Theme {
        name: "dark",
        accent: Color::Rgb(140, 200, 255),
        shimmer_base: Color::Rgb(90, 140, 200),
        shimmer_peak: Color::Rgb(255, 240, 200),
        background: Color::Rgb(18, 20, 26),
        foreground: Color::Rgb(220, 224, 232),
        muted: Color::Rgb(110, 118, 132),
        error: Color::Rgb(255, 110, 110),
        warning: Color::Rgb(255, 200, 90),
        success: Color::Rgb(120, 220, 140),
        code_bg: Color::Rgb(40, 44, 52),
        code_fg: Color::Rgb(230, 190, 120),
        user: Color::Rgb(120, 220, 230),
        tool: Color::Rgb(255, 210, 120),
        reasoning: Color::Rgb(150, 158, 170),
        selected_bg: Color::Rgb(140, 200, 255),
        selected_fg: Color::Rgb(12, 14, 18),
    },
    Theme {
        name: "light",
        accent: Color::Rgb(40, 110, 200),
        shimmer_base: Color::Rgb(120, 160, 220),
        shimmer_peak: Color::Rgb(30, 80, 160),
        background: Color::Rgb(248, 248, 244),
        foreground: Color::Rgb(30, 32, 36),
        muted: Color::Rgb(120, 124, 132),
        error: Color::Rgb(190, 40, 40),
        warning: Color::Rgb(170, 110, 0),
        success: Color::Rgb(30, 130, 60),
        code_bg: Color::Rgb(232, 232, 226),
        code_fg: Color::Rgb(150, 80, 20),
        user: Color::Rgb(20, 120, 130),
        tool: Color::Rgb(160, 100, 10),
        reasoning: Color::Rgb(110, 110, 118),
        selected_bg: Color::Rgb(40, 110, 200),
        selected_fg: Color::Rgb(255, 255, 255),
    },
    Theme {
        name: "high-contrast",
        accent: Color::Rgb(255, 255, 0),
        shimmer_base: Color::Rgb(200, 200, 0),
        shimmer_peak: Color::Rgb(255, 255, 255),
        background: Color::Rgb(0, 0, 0),
        foreground: Color::Rgb(255, 255, 255),
        muted: Color::Rgb(180, 180, 180),
        error: Color::Rgb(255, 80, 80),
        warning: Color::Rgb(255, 255, 0),
        success: Color::Rgb(80, 255, 120),
        code_bg: Color::Rgb(30, 30, 30),
        code_fg: Color::Rgb(255, 255, 255),
        user: Color::Rgb(120, 255, 255),
        tool: Color::Rgb(255, 255, 0),
        reasoning: Color::Rgb(220, 220, 220),
        selected_bg: Color::Rgb(255, 255, 0),
        selected_fg: Color::Rgb(0, 0, 0),
    },
    Theme {
        name: "forest",
        accent: Color::Rgb(130, 220, 150),
        shimmer_base: Color::Rgb(80, 160, 110),
        shimmer_peak: Color::Rgb(230, 255, 220),
        background: Color::Rgb(14, 24, 18),
        foreground: Color::Rgb(214, 230, 216),
        muted: Color::Rgb(110, 128, 114),
        error: Color::Rgb(240, 110, 110),
        warning: Color::Rgb(230, 200, 90),
        success: Color::Rgb(130, 220, 150),
        code_bg: Color::Rgb(26, 40, 30),
        code_fg: Color::Rgb(210, 220, 150),
        user: Color::Rgb(150, 230, 220),
        tool: Color::Rgb(240, 210, 120),
        reasoning: Color::Rgb(140, 160, 144),
        selected_bg: Color::Rgb(130, 220, 150),
        selected_fg: Color::Rgb(10, 20, 14),
    },
    Theme {
        name: "sunset",
        accent: Color::Rgb(255, 160, 120),
        shimmer_base: Color::Rgb(200, 100, 120),
        shimmer_peak: Color::Rgb(255, 230, 180),
        background: Color::Rgb(26, 16, 24),
        foreground: Color::Rgb(240, 226, 230),
        muted: Color::Rgb(150, 120, 140),
        error: Color::Rgb(255, 100, 110),
        warning: Color::Rgb(255, 200, 120),
        success: Color::Rgb(150, 220, 160),
        code_bg: Color::Rgb(48, 28, 42),
        code_fg: Color::Rgb(255, 210, 160),
        user: Color::Rgb(255, 180, 220),
        tool: Color::Rgb(255, 200, 120),
        reasoning: Color::Rgb(190, 160, 180),
        selected_bg: Color::Rgb(255, 160, 120),
        selected_fg: Color::Rgb(26, 12, 20),
    },
];

pub fn theme_by_name(name: &str) -> Theme {
    let lowered = name.trim().to_ascii_lowercase();
    THEMES
        .iter()
        .find(|theme| theme.name == lowered)
        .copied()
        .unwrap_or(THEMES[0])
}

pub fn theme_index(name: &str) -> usize {
    let lowered = name.trim().to_ascii_lowercase();
    THEMES
        .iter()
        .position(|theme| theme.name == lowered)
        .unwrap_or(0)
}

pub fn theme_name_at(index: usize) -> &'static str {
    THEMES[index % THEMES.len()].name
}

pub fn theme_names() -> Vec<&'static str> {
    THEMES.iter().map(|theme| theme.name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ships_five_distinct_themes() {
        let names = theme_names();
        assert_eq!(names.len(), 5);
        assert!(names.contains(&"dark"));
        assert!(names.contains(&"light"));
        assert!(names.contains(&"high-contrast"));
        let unique: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(unique.len(), 5);
    }

    #[test]
    fn unknown_theme_falls_back_to_dark() {
        assert_eq!(theme_by_name("nope").name, "dark");
        assert_eq!(theme_by_name("LIGHT").name, "light");
        assert_eq!(theme_index("sunset"), 4);
        assert_eq!(theme_name_at(5), "dark");
    }
}
