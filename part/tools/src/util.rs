use std::fs;
use std::path::{Path, PathBuf};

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

pub fn first_lines(text: &str, max_lines: usize) -> String {
    text.lines().take(max_lines).collect::<Vec<_>>().join("\n")
}

pub fn line_diff(old: &str, new: &str) -> String {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    let mut prefix = 0;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut old_end = old_lines.len();
    let mut new_end = new_lines.len();
    while old_end > prefix && new_end > prefix && old_lines[old_end - 1] == new_lines[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }
    let mut diff = format!(
        "@@ -{},{} +{},{} @@\n",
        prefix + 1,
        old_end - prefix,
        prefix + 1,
        new_end - prefix
    );
    for line in &old_lines[prefix..old_end] {
        diff.push('-');
        diff.push_str(line);
        diff.push('\n');
    }
    for line in &new_lines[prefix..new_end] {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
    }
    diff
}

pub fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect(root, root, &mut files);
    files.sort();
    files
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
}
