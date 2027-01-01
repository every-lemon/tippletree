use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRef {
    pub path: String,
    pub line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl EditorCommand {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }

    pub fn from_setting(setting: &str) -> Option<Self> {
        let parts: Vec<&str> = setting.split_whitespace().collect();
        let (program, args) = parts.split_first()?;
        Some(Self {
            program: (*program).to_string(),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
        })
    }

    pub fn for_file(&self, file: &FileRef) -> Vec<String> {
        let mut args = self.args.clone();
        if let Some(line) = file.line {
            args.push(format!("+{line}"));
        }
        args.push(file.path.clone());
        args
    }
}

pub fn resolve_editor(
    config_editor: Option<&str>,
    env_editor: Option<&str>,
    path_lookup: &dyn Fn(&str) -> bool,
) -> EditorCommand {
    for candidate in [config_editor, env_editor] {
        if let Some(value) = candidate.map(str::trim).filter(|value| !value.is_empty()) {
            if let Some(command) = EditorCommand::from_setting(value) {
                return command;
            }
        }
    }
    for fallback in ["nvim", "vim", "nano"] {
        if path_lookup(fallback) {
            return EditorCommand::new(fallback);
        }
    }
    EditorCommand::new("vi")
}

pub fn resolve_editor_from_env(config_editor: Option<&str>) -> EditorCommand {
    let env_editor = std::env::var("EDITOR").ok();
    resolve_editor(config_editor, env_editor.as_deref(), &binary_on_path)
}

fn binary_on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

pub fn parse_reference(raw: &str, cwd: &Path) -> Option<FileRef> {
    let cleaned = raw
        .trim()
        .trim_matches(|ch: char| {
            matches!(
                ch,
                '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'
            )
        })
        .trim_end_matches('.');
    if cleaned.is_empty()
        || cleaned.contains("://")
        || cleaned.contains(char::is_whitespace)
        || cleaned.starts_with("http")
    {
        return None;
    }
    let (path_part, line) = match cleaned.rsplit_once(':') {
        Some((head, tail))
            if !tail.is_empty()
                && tail.chars().all(|ch| ch.is_ascii_digit())
                && tail
                    .parse::<usize>()
                    .ok()
                    .filter(|value| *value > 0)
                    .is_some() =>
        {
            (head, tail.parse::<usize>().ok())
        }
        _ => (cleaned, None),
    };
    let path_part = path_part.trim_start_matches("./");
    if path_part.is_empty() {
        return None;
    }
    let candidate = cwd.join(path_part);
    if !candidate.is_file() {
        return None;
    }
    let normalized = if Path::new(path_part).is_absolute() {
        path_part.to_string()
    } else {
        path_part.to_string()
    };
    Some(FileRef {
        path: normalized,
        line,
    })
}

pub fn detect_in_text(text: &str, cwd: &Path) -> Vec<FileRef> {
    let mut refs = Vec::new();
    let mut push = |reference: FileRef| {
        if !refs.iter().any(|existing: &FileRef| {
            existing.path == reference.path && existing.line == reference.line
        }) {
            refs.push(reference);
        }
    };
    for (index, segment) in text.split('`').enumerate() {
        if index % 2 == 1 {
            if let Some(reference) = parse_reference(segment, cwd) {
                push(reference);
            }
            continue;
        }
        for token in segment.split_whitespace() {
            let token = token.trim_matches(|ch: char| {
                matches!(
                    ch,
                    ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | '!' | '?'
                )
            });
            let token = token.strip_prefix('@').unwrap_or(token);
            if token.is_empty() || token.contains("://") {
                continue;
            }
            if let Some(reference) = parse_reference(token, cwd) {
                push(reference);
            }
        }
    }
    refs
}

pub fn detect_in_tool(name: &str, summary: &str, output: &str, cwd: &Path) -> Vec<FileRef> {
    let mut refs = Vec::new();
    if !matches!(
        name,
        "read" | "write" | "edit" | "apply_patch" | "multi_edit" | "notebook_edit"
    ) {
        return refs;
    }
    for source in [summary, output] {
        let cleaned = source
            .replace('{', " ")
            .replace('}', " ")
            .replace('[', " ")
            .replace(']', " ")
            .replace(',', " ")
            .replace('"', " ")
            .replace(':', " ");
        for reference in detect_in_text(&cleaned, cwd) {
            if !refs.iter().any(|existing: &FileRef| {
                existing.path == reference.path && existing.line == reference.line
            }) {
                refs.push(reference);
            }
        }
    }
    refs
}

pub fn format_touched(path: &str) -> String {
    format!(" {}", path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_workspace(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-open-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "pub fn demo() {}\n").unwrap();
        fs::write(dir.join("README.md"), "# demo\n").unwrap();
        dir
    }

    #[test]
    fn parses_paths_with_and_without_line_numbers() {
        let dir = temp_workspace("parse");
        let reference = parse_reference("`src/lib.rs:42`", &dir).unwrap();
        assert_eq!(reference.path, "src/lib.rs");
        assert_eq!(reference.line, Some(42));
        assert_eq!(parse_reference("src/lib.rs", &dir).unwrap().line, None);
        assert!(parse_reference("src/missing.rs", &dir).is_none());
        assert!(parse_reference("https://example.com/x.rs", &dir).is_none());
        assert_eq!(
            parse_reference("./README.md", &dir).unwrap().path,
            "README.md"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_inline_code_and_bare_mentions() {
        let dir = temp_workspace("detect");
        let text = "Look at `src/lib.rs:7` and README.md, plus @src/lib.rs and src/missing.rs.";
        let refs = detect_in_text(text, &dir);
        assert_eq!(refs.len(), 3);
        assert_eq!(refs[0].path, "src/lib.rs");
        assert_eq!(refs[0].line, Some(7));
        assert_eq!(refs[1].path, "README.md");
        assert_eq!(refs[2].path, "src/lib.rs");
        assert_eq!(refs[2].line, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_tool_card_paths_only_for_file_tools() {
        let dir = temp_workspace("tool");
        let summary = r#"{"path":"src/lib.rs","content":"..."}"#;
        let refs = detect_in_tool("write", summary, "", &dir);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].path, "src/lib.rs");
        let refs = detect_in_tool("read", r#"{"path":"README.md"}"#, "", &dir);
        assert_eq!(refs[0].path, "README.md");
        assert!(detect_in_tool("shell", r#"{"command":"cat src/lib.rs"}"#, "", &dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_editor_command_with_line_support() {
        let command = EditorCommand::from_setting("code --wait").unwrap();
        let file = FileRef {
            path: "src/lib.rs".to_string(),
            line: Some(12),
        };
        assert_eq!(command.program, "code");
        assert_eq!(command.for_file(&file), vec!["--wait", "+12", "src/lib.rs"]);
        let no_line = FileRef {
            path: "README.md".to_string(),
            line: None,
        };
        assert_eq!(command.for_file(&no_line), vec!["--wait", "README.md"]);
    }

    #[test]
    fn resolve_editor_prefers_config_then_env_then_fallbacks() {
        let command = resolve_editor(Some("nvim"), Some("vim"), &|name| name == "nano");
        assert_eq!(command.program, "nvim");
        let command = resolve_editor(None, Some("vim -f"), &|_| false);
        assert_eq!(command.program, "vim");
        assert_eq!(command.args, vec!["-f"]);
        let command = resolve_editor(None, None, &|name| name == "nano");
        assert_eq!(command.program, "nano");
        let command = resolve_editor(None, None, &|_| false);
        assert_eq!(command.program, "vi");
    }
}
