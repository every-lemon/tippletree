use std::fs;
use std::path::{Path, PathBuf};

use glob::{MatchOptions, Pattern};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

pub(crate) enum BoundedLine {
    Line(String),
    Skipped,
    Eof,
}

pub(crate) async fn read_line_bounded<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<BoundedLine> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if oversized || buffer.is_empty() {
                return Ok(BoundedLine::Eof);
            }
            return Ok(BoundedLine::Line(
                String::from_utf8_lossy(&buffer).into_owned(),
            ));
        }
        if let Some(position) = available.iter().position(|byte| *byte == b'\n') {
            if !oversized && buffer.len() + position <= max_bytes {
                buffer.extend_from_slice(&available[..position]);
                reader.consume(position + 1);
                return Ok(BoundedLine::Line(
                    String::from_utf8_lossy(&buffer).into_owned(),
                ));
            }
            reader.consume(position + 1);
            return Ok(BoundedLine::Skipped);
        }
        if !oversized {
            if buffer.len() + available.len() > max_bytes {
                oversized = true;
                buffer.clear();
            } else {
                buffer.extend_from_slice(available);
            }
        }
        let consumed = available.len();
        reader.consume(consumed);
    }
}

const SKIPPED_DIRS: [&str; 4] = [".git", "node_modules", "target", ".tipple"];

pub fn truncate_output(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(max_chars).collect();
    truncated.push_str("\n[output truncated]");
    truncated
}

pub const MAX_PREVIEW_LINE_CHARS: usize = 200;

pub fn first_lines(text: &str, max_lines: usize) -> String {
    text.lines()
        .take(max_lines)
        .map(clip_preview_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn clip_preview_line(line: &str) -> String {
    if line.chars().count() <= MAX_PREVIEW_LINE_CHARS {
        return line.to_string();
    }
    let mut clipped: String = line.chars().take(MAX_PREVIEW_LINE_CHARS).collect();
    clipped.push('…');
    clipped
}

pub fn line_diff(old: &str, new: &str) -> String {
    if old == new {
        return String::new();
    }
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    let old_no_newline = !old.is_empty() && !old.ends_with('\n');
    let new_no_newline = !new.is_empty() && !new.ends_with('\n');
    let (prefix, old_end, new_end) = if old_lines == new_lines {
        let end = old_lines.len();
        (end.saturating_sub(1), end, end)
    } else {
        let mut prefix = 0;
        while prefix < old_lines.len()
            && prefix < new_lines.len()
            && old_lines[prefix] == new_lines[prefix]
        {
            prefix += 1;
        }
        let mut old_end = old_lines.len();
        let mut new_end = new_lines.len();
        while old_end > prefix
            && new_end > prefix
            && old_lines[old_end - 1] == new_lines[new_end - 1]
        {
            old_end -= 1;
            new_end -= 1;
        }
        (prefix, old_end, new_end)
    };
    let mut diff = format!(
        "@@ -{},{} +{},{} @@\n",
        prefix + 1,
        old_end.saturating_sub(prefix),
        prefix + 1,
        new_end.saturating_sub(prefix)
    );
    for (index, line) in old_lines[prefix..old_end].iter().enumerate() {
        diff.push('-');
        diff.push_str(line);
        diff.push('\n');
        if old_no_newline && prefix + index + 1 == old_lines.len() {
            diff.push_str("\\ No newline at end of file\n");
        }
    }
    for (index, line) in new_lines[prefix..new_end].iter().enumerate() {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
        if new_no_newline && prefix + index + 1 == new_lines.len() {
            diff.push_str("\\ No newline at end of file\n");
        }
    }
    diff
}

pub fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect(root, root, &mut files);
    files.sort();
    files
}

struct IgnoreRule {
    pattern: Pattern,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

impl IgnoreRule {
    fn matches(&self, relative: &Path, is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        if self.anchored {
            return self
                .pattern
                .matches_path_with(relative, anchored_match_options());
        }
        let components: Vec<_> = relative.components().collect();
        let checked = if is_dir {
            &components[..]
        } else {
            &components[components.len().saturating_sub(1)..]
        };
        checked
            .iter()
            .any(|component| self.pattern.matches_path(Path::new(component.as_os_str())))
    }
}

fn anchored_match_options() -> MatchOptions {
    MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    }
}

fn load_ignore_rules(root: &Path) -> Vec<IgnoreRule> {
    let Ok(text) = fs::read_to_string(root.join(".gitignore")) else {
        return Vec::new();
    };
    let mut rules = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (negated, rest) = match trimmed.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, trimmed),
        };
        let (dir_only, rest) = match rest.strip_suffix('/') {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        let (anchored, rest) = match rest.strip_prefix('/') {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        let anchored = anchored || rest.contains('/');
        if rest.is_empty() {
            continue;
        }
        let Ok(pattern) = Pattern::new(rest) else {
            continue;
        };
        rules.push(IgnoreRule {
            pattern,
            negated,
            dir_only,
            anchored,
        });
    }
    rules
}

pub fn walk_search_files(root: &Path) -> Vec<PathBuf> {
    let rules = load_ignore_rules(root);
    let mut files = Vec::new();
    collect_search(root, root, &rules, &mut files);
    files.sort();
    files
}

fn is_ignored(rules: &[IgnoreRule], relative: &Path, is_dir: bool) -> bool {
    let mut ignored = false;
    for rule in rules {
        if rule.matches(relative, is_dir) {
            ignored = !rule.negated;
        }
    }
    ignored
}

fn collect_search(root: &Path, current: &Path, rules: &[IgnoreRule], files: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(current) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut children: Vec<(PathBuf, bool)> = Vec::new();
    for entry in entries.flatten() {
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let path = entry.path();
        let relative = match path.strip_prefix(root) {
            Ok(relative) => relative.to_path_buf(),
            Err(_) => continue,
        };
        if file_type.is_dir() {
            let name = name.to_string_lossy();
            if SKIPPED_DIRS.contains(&name.as_ref()) {
                continue;
            }
            if is_ignored(rules, &relative, true) {
                continue;
            }
            children.push((path, true));
        } else if file_type.is_file() {
            if is_ignored(rules, &relative, false) {
                continue;
            }
            children.push((path, false));
        }
    }
    for (path, is_dir) in children {
        if is_dir {
            collect_search(root, &path, rules, files);
        } else if let Ok(relative) = path.strip_prefix(root) {
            files.push(relative.to_path_buf());
        }
    }
}

fn collect(root: &Path, current: &Path, files: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(current) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut children: Vec<(PathBuf, bool)> = Vec::new();
    for entry in entries.flatten() {
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let path = entry.path();
        if file_type.is_dir() {
            let name = name.to_string_lossy();
            if SKIPPED_DIRS.contains(&name.as_ref()) {
                continue;
            }
            children.push((path, true));
        } else if file_type.is_file() {
            children.push((path, false));
        }
    }
    for (path, is_dir) in children {
        if is_dir {
            collect(root, &path, files);
        } else if let Ok(relative) = path.strip_prefix(root) {
            files.push(relative.to_path_buf());
        }
    }
}

pub fn path_to_display(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_long_output() {
        let truncated = truncate_output(&"a".repeat(20), 10);
        assert!(truncated.starts_with(&"a".repeat(10)));
        assert!(truncated.ends_with("[output truncated]"));
    }

    #[test]
    fn keeps_short_output_untouched() {
        assert_eq!(truncate_output("short", 10), "short");
    }

    #[test]
    fn diff_shows_changed_lines() {
        let diff = line_diff("a\nb\nc\n", "a\nB\nc\n");
        assert!(diff.contains("-b"));
        assert!(diff.contains("+B"));
        assert!(!diff.contains("-a"));
    }

    #[test]
    fn diff_handles_insertions() {
        let diff = line_diff("a\nc\n", "a\nb\nc\n");
        assert!(diff.contains("+b"));
        assert!(!diff.contains("-a"));
    }

    #[test]
    fn diff_marks_missing_trailing_newline() {
        assert_eq!(line_diff("a\n", "a\n"), "");
        let removed = line_diff("a\n", "a");
        assert!(
            removed.contains("-a\n+a\n\\ No newline at end of file\n"),
            "{removed}"
        );
        assert!(!removed.contains("-a\n\\ No newline"), "{removed}");
        let added = line_diff("a", "a\n");
        assert!(
            added.contains("-a\n\\ No newline at end of file\n+a\n"),
            "{added}"
        );
        let body = line_diff("a\nb", "a\nB");
        assert!(
            body.contains("-b\n\\ No newline at end of file\n"),
            "{body}"
        );
        assert!(
            body.contains("+B\n\\ No newline at end of file\n"),
            "{body}"
        );
    }

    #[test]
    fn search_walk_respects_gitignore() {
        let dir = std::env::temp_dir().join(format!("tipple-walk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("secret")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join(".gitignore"),
            "ignored.txt\nsecret/\n*.log\n!keep.log\n",
        )
        .unwrap();
        fs::write(dir.join("ignored.txt"), "skip").unwrap();
        fs::write(dir.join("secret/a.txt"), "skip").unwrap();
        fs::write(dir.join("debug.log"), "skip").unwrap();
        fs::write(dir.join("keep.log"), "keep").unwrap();
        fs::write(dir.join("src/main.rs"), "keep").unwrap();
        let files: Vec<String> = walk_search_files(&dir)
            .into_iter()
            .map(|path| path_to_display(&path))
            .collect();
        assert_eq!(
            files,
            vec![
                ".gitignore".to_string(),
                "keep.log".to_string(),
                "src/main.rs".to_string()
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn first_lines_clips_a_single_long_line() {
        let long = "é".repeat(MAX_PREVIEW_LINE_CHARS + 50);
        let preview = first_lines(&long, 12);
        assert_eq!(preview.chars().count(), MAX_PREVIEW_LINE_CHARS + 1);
        assert!(preview.ends_with('…'));
        assert!(preview
            .chars()
            .take(MAX_PREVIEW_LINE_CHARS)
            .all(|ch| ch == 'é'));

        let ascii = "x".repeat(100_000);
        let preview = first_lines(&ascii, 12);
        assert_eq!(preview.chars().count(), MAX_PREVIEW_LINE_CHARS + 1);

        let short = "first line\nsecond line\nthird line";
        assert_eq!(first_lines(short, 2), "first line\nsecond line");
    }
}
