use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::canvas::Color;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeSource {
    BuiltIn,
    User,
    Project,
}

impl ThemeSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::BuiltIn => "built-in",
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

pub const TOKEN_NAMES: [&str; 16] = [
    "accent",
    "shimmer_base",
    "shimmer_peak",
    "background",
    "foreground",
    "muted",
    "error",
    "warning",
    "success",
    "code_bg",
    "code_fg",
    "user",
    "tool",
    "reasoning",
    "selected_bg",
    "selected_fg",
];

pub const DEFAULT_THEME: &str = "tippletree";

pub const THEMES: [Theme; 6] = [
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
        name: "tippletree",
        accent: Color::Rgb(0x1f, 0x7a, 0x4c),
        shimmer_base: Color::Rgb(0x14, 0x52, 0x3b),
        shimmer_peak: Color::Rgb(0x8b, 0xd6, 0xac),
        background: Color::Rgb(0x0d, 0x1f, 0x1a),
        foreground: Color::Rgb(0xea, 0xf4, 0xee),
        muted: Color::Rgb(0x3e, 0x8f, 0x6c),
        error: Color::Rgb(0xd9, 0x7a, 0x6a),
        warning: Color::Rgb(0xc9, 0xc2, 0x6a),
        success: Color::Rgb(0x3f, 0xae, 0x7a),
        code_bg: Color::Rgb(0x10, 0x2c, 0x24),
        code_fg: Color::Rgb(0x9e, 0xd8, 0xb8),
        user: Color::Rgb(0x6f, 0xcf, 0x97),
        tool: Color::Rgb(0x8f, 0xd3, 0xa8),
        reasoning: Color::Rgb(0x8f, 0xbf, 0xa5),
        selected_bg: Color::Rgb(0x1f, 0x7a, 0x4c),
        selected_fg: Color::Rgb(0xea, 0xf4, 0xee),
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

pub const STARTER_TEMPLATE: &str = r##"# TippleTree custom theme template.
# Copy this file to <name>.toml in the same folder (or in .tippletree/themes/)
# to add a theme named after the file. All tokens accept #rrggbb hex colours.
accent = "#8cc8ff"
shimmer_base = "#5a8cc8"
shimmer_peak = "#fff0c8"
background = "#12141a"
foreground = "#dce0e8"
muted = "#6e7684"
error = "#ff6e6e"
warning = "#ffc85a"
success = "#78dc8c"
code_bg = "#282c34"
code_fg = "#e6be78"
user = "#78dce6"
tool = "#ffd278"
reasoning = "#969eaa"
selected_bg = "#8cc8ff"
selected_fg = "#0c0e12"
"##;

pub const TEMPLATE_FILE_NAME: &str = "template.toml.example";

#[derive(Debug, Clone)]
pub struct ThemeCatalog {
    themes: Vec<Theme>,
    sources: Vec<ThemeSource>,
    paths: Vec<Option<PathBuf>>,
    warnings: Vec<String>,
}

impl ThemeCatalog {
    pub fn builtin() -> Self {
        Self {
            themes: THEMES.to_vec(),
            sources: vec![ThemeSource::BuiltIn; THEMES.len()],
            paths: vec![None; THEMES.len()],
            warnings: Vec::new(),
        }
    }

    pub fn load_with_dirs(user_dir: &Path, project_dir: &Path) -> Self {
        let mut catalog = Self::builtin();
        catalog.merge_dir(user_dir, ThemeSource::User);
        catalog.merge_dir(project_dir, ThemeSource::Project);
        catalog.sort();
        catalog
    }

    fn sort(&mut self) {
        let mut entries: Vec<(Theme, ThemeSource, Option<PathBuf>)> = self
            .themes
            .drain(..)
            .zip(self.sources.drain(..))
            .zip(self.paths.drain(..))
            .map(|((theme, source), path)| (theme, source, path))
            .collect();
        entries.sort_by_key(|(theme, _, _)| {
            let rank = THEMES
                .iter()
                .position(|builtin| builtin.name == theme.name)
                .unwrap_or(usize::MAX);
            (rank, theme.name)
        });
        for (theme, source, path) in entries {
            self.themes.push(theme);
            self.sources.push(source);
            self.paths.push(path);
        }
    }

    fn merge_dir(&mut self, dir: &Path, source: ThemeSource) {
        let mut files: Vec<PathBuf> = match fs::read_dir(dir) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| {
                    path.is_file()
                        && path
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .map(|ext| ext.eq_ignore_ascii_case("toml"))
                            .unwrap_or(false)
                })
                .collect(),
            Err(_) => return,
        };
        files.sort();
        for path in files {
            let Some(name) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(|stem| stem.trim().to_ascii_lowercase())
                .filter(|name| !name.is_empty())
            else {
                self.warnings.push(format!(
                    "themes: skipped {}: file name has no usable theme name",
                    path.display()
                ));
                continue;
            };
            let raw = match fs::read_to_string(&path) {
                Ok(raw) => raw,
                Err(err) => {
                    self.warnings
                        .push(format!("themes: skipped {}: {err}", path.display()));
                    continue;
                }
            };
            match parse_theme(&name, &raw) {
                Ok(theme) => self.upsert(theme, source, path),
                Err(reason) => self
                    .warnings
                    .push(format!("themes: skipped {}: {reason}", path.display())),
            }
        }
    }

    fn upsert(&mut self, theme: Theme, source: ThemeSource, path: PathBuf) {
        if let Some(index) = self
            .themes
            .iter()
            .position(|existing| existing.name == theme.name)
        {
            self.themes[index] = theme;
            self.sources[index] = source;
            self.paths[index] = Some(path);
        } else {
            self.themes.push(theme);
            self.sources.push(source);
            self.paths.push(Some(path));
        }
    }

    pub fn themes(&self) -> &[Theme] {
        &self.themes
    }

    pub fn len(&self) -> usize {
        self.themes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.themes.is_empty()
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.themes.iter().map(|theme| theme.name).collect()
    }

    pub fn by_name(&self, name: &str) -> Theme {
        let lowered = name.trim().to_ascii_lowercase();
        let lookup = if lowered.is_empty() || lowered == "default" {
            DEFAULT_THEME
        } else {
            lowered.as_str()
        };
        self.themes
            .iter()
            .find(|theme| theme.name.eq_ignore_ascii_case(lookup))
            .copied()
            .or_else(|| {
                self.themes
                    .iter()
                    .find(|theme| theme.name == DEFAULT_THEME)
                    .copied()
            })
            .unwrap_or(THEMES[0])
    }

    pub fn index(&self, name: &str) -> usize {
        let lowered = name.trim().to_ascii_lowercase();
        let lookup = if lowered.is_empty() || lowered == "default" {
            DEFAULT_THEME
        } else {
            lowered.as_str()
        };
        self.themes
            .iter()
            .position(|theme| theme.name.eq_ignore_ascii_case(lookup))
            .unwrap_or_else(|| {
                self.themes
                    .iter()
                    .position(|theme| theme.name == DEFAULT_THEME)
                    .unwrap_or(0)
            })
    }

    pub fn name_at(&self, index: usize) -> &'static str {
        if self.themes.is_empty() {
            return THEMES[0].name;
        }
        self.themes[index % self.themes.len()].name
    }

    pub fn entries(&self) -> impl Iterator<Item = (&Theme, ThemeSource, Option<&Path>)> {
        self.themes
            .iter()
            .zip(self.sources.iter().copied())
            .zip(self.paths.iter().map(|path| path.as_deref()))
            .map(|((theme, source), path)| (theme, source, path))
    }
}

fn parse_theme(name: &str, raw: &str) -> Result<Theme, String> {
    let value: toml::Value = toml::from_str(raw).map_err(|err| format!("invalid TOML: {err}"))?;
    let table = value
        .as_table()
        .ok_or_else(|| "theme file must be a table of colour tokens".to_string())?;
    let mut theme = THEMES[0];
    theme.name = Box::leak(name.to_string().into_boxed_str());
    let mut seen: HashMap<&str, Color> = HashMap::new();
    for (key, value) in table {
        if !TOKEN_NAMES.contains(&key.as_str()) {
            return Err(format!(
                "unknown colour token `{key}` (expected one of {})",
                TOKEN_NAMES.join(", ")
            ));
        }
        let text = value
            .as_str()
            .ok_or_else(|| format!("token `{key}` must be a hex colour string"))?;
        let color = parse_hex(text)
            .ok_or_else(|| format!("token `{key}` is not a #rrggbb hex colour: {text:?}"))?;
        seen.insert(key.as_str(), color);
    }
    for (key, color) in seen {
        let _ = set_token(&mut theme, key, color);
    }
    Ok(theme)
}

fn parse_hex(value: &str) -> Option<Color> {
    let trimmed = value.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Color::Rgb(r, g, b))
        }
        3 => {
            let r = u8::from_str_radix(&hex[0..1].repeat(2), 16).ok()?;
            let g = u8::from_str_radix(&hex[1..2].repeat(2), 16).ok()?;
            let b = u8::from_str_radix(&hex[2..3].repeat(2), 16).ok()?;
            Some(Color::Rgb(r, g, b))
        }
        _ => None,
    }
}

fn set_token(theme: &mut Theme, key: &str, color: Color) -> bool {
    match key {
        "accent" => theme.accent = color,
        "shimmer_base" => theme.shimmer_base = color,
        "shimmer_peak" => theme.shimmer_peak = color,
        "background" => theme.background = color,
        "foreground" => theme.foreground = color,
        "muted" => theme.muted = color,
        "error" => theme.error = color,
        "warning" => theme.warning = color,
        "success" => theme.success = color,
        "code_bg" => theme.code_bg = color,
        "code_fg" => theme.code_fg = color,
        "user" => theme.user = color,
        "tool" => theme.tool = color,
        "reasoning" => theme.reasoning = color,
        "selected_bg" => theme.selected_bg = color,
        "selected_fg" => theme.selected_fg = color,
        _ => return false,
    }
    true
}

pub fn config_themes_dir() -> PathBuf {
    tipple_config::paths().config_dir.join("themes")
}

pub fn project_themes_dir() -> PathBuf {
    PathBuf::from(".tippletree").join("themes")
}

pub fn ensure_starter_template(themes_dir: &Path) -> Option<PathBuf> {
    let template = themes_dir.join(TEMPLATE_FILE_NAME);
    if template.exists() {
        return None;
    }
    let has_custom = fs::read_dir(themes_dir)
        .ok()
        .map(|entries| {
            entries.filter_map(|entry| entry.ok()).any(|entry| {
                entry
                    .path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.eq_ignore_ascii_case("toml"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);
    if has_custom {
        return None;
    }
    fs::create_dir_all(themes_dir).ok()?;
    fs::write(&template, STARTER_TEMPLATE).ok()?;
    Some(template)
}

static DEFAULT_CATALOG: OnceLock<ThemeCatalog> = OnceLock::new();

pub fn default_catalog() -> &'static ThemeCatalog {
    DEFAULT_CATALOG.get_or_init(|| {
        let user_dir = config_themes_dir();
        let _ = ensure_starter_template(&user_dir);
        ThemeCatalog::load_with_dirs(&user_dir, &project_themes_dir())
    })
}

pub fn theme_count() -> usize {
    default_catalog().len()
}

pub fn theme_by_name(name: &str) -> Theme {
    default_catalog().by_name(name)
}

pub fn theme_index(name: &str) -> usize {
    default_catalog().index(name)
}

pub fn theme_name_at(index: usize) -> &'static str {
    default_catalog().name_at(index)
}

pub fn theme_names() -> Vec<&'static str> {
    default_catalog().names()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dirs() -> (PathBuf, PathBuf) {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("tipple-theme-test-{}-{id}", std::process::id()));
        let user = root.join("user");
        let project = root.join("project");
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(&project).unwrap();
        (user, project)
    }

    fn write_theme(dir: &Path, name: &str, accent: &str) {
        fs::write(
            dir.join(format!("{name}.toml")),
            format!("accent = \"{accent}\"\nbackground = \"#010203\"\n"),
        )
        .unwrap();
    }

    #[test]
    fn ships_brand_and_alternate_themes() {
        let names = theme_names();
        assert_eq!(names.len(), 6);
        assert!(names.contains(&"tippletree"));
        assert!(names.contains(&"dark"));
        assert!(names.contains(&"light"));
        assert!(names.contains(&"high-contrast"));
        let unique: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(unique.len(), 6);
    }

    #[test]
    fn unknown_theme_falls_back_to_brand_default() {
        assert_eq!(theme_by_name("nope").name, "tippletree");
        assert_eq!(theme_by_name("default").name, "tippletree");
        assert_eq!(theme_by_name("LIGHT").name, "light");
        assert_eq!(theme_index("sunset"), 5);
        assert_eq!(theme_name_at(6), "dark");
    }

    #[test]
    fn loads_custom_themes_after_builtins() {
        let (user, project) = temp_dirs();
        write_theme(&user, "aurora", "#112233");
        let catalog = ThemeCatalog::load_with_dirs(&user, &project);
        assert_eq!(catalog.len(), 7);
        assert_eq!(catalog.names()[0], "dark");
        assert_eq!(catalog.names()[6], "aurora");
        let aurora = catalog.by_name("aurora");
        assert_eq!(aurora.accent, Color::Rgb(0x11, 0x22, 0x33));
        assert_eq!(aurora.background, Color::Rgb(0x01, 0x02, 0x03));
        assert_eq!(aurora.error, THEMES[0].error);
        assert!(catalog.warnings().is_empty());
        let entry = catalog
            .entries()
            .find(|(theme, _, _)| theme.name == "aurora")
            .unwrap();
        assert_eq!(entry.1, ThemeSource::User);
        assert!(entry.2.unwrap().ends_with("aurora.toml"));
    }

    #[test]
    fn malformed_themes_are_reported_not_fatal() {
        let (user, project) = temp_dirs();
        fs::write(user.join("broken.toml"), "accent = \"nope\"\n").unwrap();
        fs::write(user.join("bad-syntax.toml"), "accent = \n").unwrap();
        fs::write(user.join("unknown.toml"), "glitter = \"#ffffff\"\n").unwrap();
        fs::write(user.join("not-string.toml"), "accent = 42\n").unwrap();
        write_theme(&user, "good", "#aabbcc");
        let catalog = ThemeCatalog::load_with_dirs(&user, &project);
        assert_eq!(catalog.len(), 7);
        assert!(catalog.names().contains(&"good"));
        assert!(!catalog.names().contains(&"broken"));
        assert_eq!(catalog.warnings().len(), 4);
        let joined = catalog.warnings().join("\n");
        assert!(joined.contains("broken.toml"));
        assert!(joined.contains("not a #rrggbb hex colour"));
        assert!(joined.contains("unknown colour token `glitter`"));
        assert!(joined.contains("invalid TOML"));
    }

    #[test]
    fn project_theme_overrides_user_and_user_overrides_builtin() {
        let (user, project) = temp_dirs();
        write_theme(&user, "aurora", "#111111");
        write_theme(&project, "aurora", "#222222");
        write_theme(&user, "dark", "#333333");
        let catalog = ThemeCatalog::load_with_dirs(&user, &project);
        let aurora = catalog.by_name("aurora");
        assert_eq!(aurora.accent, Color::Rgb(0x22, 0x22, 0x22));
        let entry = catalog
            .entries()
            .find(|(theme, _, _)| theme.name == "aurora")
            .unwrap();
        assert_eq!(entry.1, ThemeSource::Project);
        assert_eq!(catalog.by_name("dark").accent, Color::Rgb(0x33, 0x33, 0x33));
        assert_eq!(
            catalog
                .names()
                .iter()
                .filter(|name| **name == "dark")
                .count(),
            1
        );
        assert_eq!(catalog.len(), 7);
    }

    #[test]
    fn three_digit_hex_is_expanded() {
        assert_eq!(parse_hex("#abc"), Some(Color::Rgb(0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_hex("010203"), Some(Color::Rgb(1, 2, 3)));
        assert_eq!(parse_hex("#12345"), None);
    }

    #[test]
    fn starter_template_is_valid_and_written_once() {
        let (user, project) = temp_dirs();
        let first = ensure_starter_template(&user).expect("template written");
        assert!(first.exists());
        assert!(ensure_starter_template(&user).is_none());
        let parsed = parse_theme("template", STARTER_TEMPLATE).unwrap();
        assert_eq!(parsed.background, THEMES[0].background);
        let catalog = ThemeCatalog::load_with_dirs(&user, &project);
        assert_eq!(catalog.len(), 6);
        assert!(catalog.warnings().is_empty());
    }
}
