use std::fs;
use std::path::PathBuf;

use crate::state::{DEFAULT_SIDEBAR_WIDTH, SIDEBAR_MAX_PANE, SIDEBAR_MIN_PANE};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuiPrefs {
    pub sidebar_width: u16,
    pub mouse_enabled: bool,
    pub reduced_motion: bool,
    pub wrap_enabled: bool,
    pub notify_enabled: bool,
    pub notify_sound: bool,
    pub notify_command: String,
}

impl Default for TuiPrefs {
    fn default() -> Self {
        Self {
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            mouse_enabled: true,
            reduced_motion: false,
            wrap_enabled: true,
            notify_enabled: true,
            notify_sound: true,
            notify_command: String::new(),
        }
    }
}

pub fn prefs_path() -> PathBuf {
    tipple_config::paths().config_dir.join("tui.toml")
}

pub fn parse_prefs(contents: &str) -> TuiPrefs {
    let mut prefs = TuiPrefs::default();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"');
        match key {
            "sidebar_width" => {
                if let Ok(width) = value.parse::<u16>() {
                    prefs.sidebar_width = width.clamp(SIDEBAR_MIN_PANE, SIDEBAR_MAX_PANE);
                }
            }
            "mouse" => prefs.mouse_enabled = parse_bool(value, true),
            "animations" => prefs.reduced_motion = !parse_bool(value, true),
            "wrap" => prefs.wrap_enabled = parse_bool(value, true),
            "notify" => prefs.notify_enabled = parse_bool(value, true),
            "notify_sound" => prefs.notify_sound = parse_bool(value, true),
            "notify_command" => prefs.notify_command = unescape_pref(value),
            _ => {}
        }
    }
    prefs
}

fn escape_pref(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch => out.push(ch),
        }
    }
    out
}

fn unescape_pref(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn parse_bool(value: &str, default: bool) -> bool {
    match value.to_ascii_lowercase().as_str() {
        "true" | "on" | "1" | "yes" => true,
        "false" | "off" | "0" | "no" => false,
        _ => default,
    }
}

pub fn render_prefs(prefs: &TuiPrefs) -> String {
    format!(
        "sidebar_width = {}\nmouse = {}\nanimations = {}\nwrap = {}\nnotify = {}\nnotify_sound = {}\nnotify_command = \"{}\"\n",
        prefs.sidebar_width,
        prefs.mouse_enabled,
        !prefs.reduced_motion,
        prefs.wrap_enabled,
        prefs.notify_enabled,
        prefs.notify_sound,
        escape_pref(&prefs.notify_command)
    )
}

pub fn load_prefs() -> TuiPrefs {
    let mut prefs = match fs::read_to_string(prefs_path()) {
        Ok(contents) => parse_prefs(&contents),
        Err(_) => TuiPrefs::default(),
    };
    if let Ok(value) = std::env::var("TIPPLETREE_MOUSE") {
        prefs.mouse_enabled = parse_bool(value.trim(), prefs.mouse_enabled);
    }
    if let Ok(value) = std::env::var("TIPPLETREE_ANIMATIONS") {
        prefs.reduced_motion = !parse_bool(value.trim(), !prefs.reduced_motion);
    }
    if let Ok(value) = std::env::var("TIPPLETREE_NOTIFY_SOUND") {
        prefs.notify_sound = parse_bool(value.trim(), prefs.notify_sound);
    }
    if let Ok(value) = std::env::var("TIPPLETREE_NOTIFY_COMMAND") {
        prefs.notify_command = value;
    }
    prefs
}

pub fn save_prefs(prefs: &TuiPrefs) -> std::io::Result<()> {
    let path = prefs_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, render_prefs(prefs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sensible() {
        let prefs = TuiPrefs::default();
        assert_eq!(prefs.sidebar_width, DEFAULT_SIDEBAR_WIDTH);
        assert!(prefs.mouse_enabled);
        assert!(!prefs.reduced_motion);
        assert!(prefs.wrap_enabled);
        assert!(prefs.notify_enabled);
        assert!(prefs.notify_sound);
        assert!(prefs.notify_command.is_empty());
    }

    #[test]
    fn render_and_parse_round_trip() {
        let prefs = TuiPrefs {
            sidebar_width: 44,
            mouse_enabled: false,
            reduced_motion: true,
            wrap_enabled: false,
            notify_enabled: false,
            notify_sound: false,
            notify_command: "notify-send TippleTree".to_string(),
        };
        let rendered = render_prefs(&prefs);
        let parsed = parse_prefs(&rendered);
        assert_eq!(parsed, prefs);
    }

    #[test]
    fn notify_command_with_quotes_and_newlines_round_trips() {
        let prefs = TuiPrefs {
            notify_command: "notify-send \"Build done\"\nprintf 'x' \\ ok".to_string(),
            ..TuiPrefs::default()
        };
        let rendered = render_prefs(&prefs);
        assert_eq!(
            rendered
                .lines()
                .filter(|line| line.starts_with("notify_command"))
                .count(),
            1,
            "{rendered}"
        );
        let parsed = parse_prefs(&rendered);
        assert_eq!(parsed.notify_command, prefs.notify_command);
    }

    #[test]
    fn parse_clamps_width_and_ignores_garbage() {
        let parsed =
            parse_prefs("sidebar_width = 500\nmouse = maybe\n# comment\nanimations = off\n");
        assert_eq!(parsed.sidebar_width, SIDEBAR_MAX_PANE);
        assert!(parsed.mouse_enabled);
        assert!(parsed.reduced_motion);
        let tiny = parse_prefs("sidebar_width = 1");
        assert_eq!(tiny.sidebar_width, SIDEBAR_MIN_PANE);
    }
}
