use std::path::Path;
use std::process::Command;

use crate::state::{DiffLine, FileEntry};

pub const MAX_WORKSPACE_FILES: usize = 4000;

pub fn find_files(cwd: &Path, limit: usize) -> Vec<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["ls-files", "--cached", "--others", "--exclude-standard"])
        .output();
    if let Ok(output) = output {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            let mut files: Vec<String> = text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| line.to_string())
                .collect();
            files.sort();
            files.dedup();
            files.truncate(limit);
            return files;
        }
    }
    walk_workspace(cwd, 4, limit, "")
}

fn walk_workspace(dir: &Path, depth: u8, limit: usize, prefix: &str) -> Vec<String> {
    let mut files = Vec::new();
    if depth == 0 || files.len() >= limit {
        return files;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return files;
    };
    let mut names: Vec<_> = entries.flatten().collect();
    names.sort_by_key(|entry| entry.file_name());
    for entry in names {
        if files.len() >= limit {
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        if path.is_dir() {
            files.extend(walk_workspace(&path, depth - 1, limit - files.len(), &rel));
        } else {
            files.push(rel);
        }
    }
    files
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitContext {
    pub branch: Option<String>,
    pub dirty: usize,
}

pub fn git_context(cwd: &Path) -> GitContext {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output();
    let branch = match output {
        Ok(output) if output.status.success() => {
            let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if name.is_empty() {
                None
            } else {
                Some(name)
            }
        }
        _ => None,
    };
    if branch.is_none() {
        return GitContext::default();
    }
    let status = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["status", "--porcelain"])
        .output();
    let dirty = match status {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count(),
        _ => 0,
    };
    GitContext { branch, dirty }
}

pub fn scan(cwd: &Path) -> (Vec<FileEntry>, Vec<DiffLine>) {
    (scan_files(cwd), scan_diff(cwd))
}

pub fn scan_files(cwd: &Path) -> Vec<FileEntry> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["status", "--porcelain"])
        .output();
    if let Ok(output) = output {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            return parse_status(&text);
        }
    }
    walk_files(cwd, 2)
}

fn parse_status(text: &str) -> Vec<FileEntry> {
    let mut entries = Vec::new();
    for line in text.lines() {
        if line.len() < 4 {
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let status = if chars.first() == Some(&' ') {
            chars.get(1).copied().unwrap_or(' ')
        } else {
            chars.first().copied().unwrap_or(' ')
        };
        let path = line[3..].trim();
        let path = match path.rfind(" -> ") {
            Some(index) => &path[index + 4..],
            None => path,
        };
        let mark = match status {
            'M' => Some('M'),
            'A' => Some('A'),
            'D' => Some('D'),
            '?' => Some('?'),
            'R' => Some('R'),
            _ => None,
        };
        entries.push(FileEntry {
            path: path.to_string(),
            status: mark,
        });
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    entries
}

fn walk_files(cwd: &Path, depth: u8) -> Vec<FileEntry> {
    let mut entries = Vec::new();
    let Ok(read_dir) = std::fs::read_dir(cwd) else {
        return entries;
    };
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            if depth > 1 {
                let base = path.strip_prefix(cwd).unwrap_or(&path);
                for child in walk_files(&path, depth - 1) {
                    entries.push(FileEntry {
                        path: format!("{}/{}", base.display(), child.path),
                        status: None,
                    });
                }
            }
        } else {
            entries.push(FileEntry {
                path: name,
                status: None,
            });
        }
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    entries.truncate(200);
    entries
}

pub fn scan_diff(cwd: &Path) -> Vec<DiffLine> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["diff", "--no-color"])
        .output();
    if let Ok(output) = output {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            return parse_diff(&text);
        }
    }
    Vec::new()
}

pub fn scan_staged_diff(cwd: &Path) -> Vec<DiffLine> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["diff", "--cached", "--no-color"])
        .output();
    if let Ok(output) = output {
        if output.status.success() {
            return parse_diff(&String::from_utf8_lossy(&output.stdout));
        }
    }
    Vec::new()
}

pub fn parse_diff(text: &str) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    let mut in_hunk = false;
    for line in text.lines() {
        if line.starts_with("diff --git") || line.starts_with("index ") {
            in_hunk = false;
            continue;
        }
        if !in_hunk && (line.starts_with("+++") || line.starts_with("---")) {
            continue;
        }
        if let Some(rest) = line.strip_prefix('+') {
            lines.push(DiffLine {
                kind: '+',
                text: rest.to_string(),
            });
        } else if let Some(rest) = line.strip_prefix('-') {
            lines.push(DiffLine {
                kind: '-',
                text: rest.to_string(),
            });
        } else if let Some(rest) = line.strip_prefix('@') {
            in_hunk = true;
            lines.push(DiffLine {
                kind: '@',
                text: format!("@{rest}"),
            });
        } else if let Some(rest) = line.strip_prefix(' ') {
            lines.push(DiffLine {
                kind: ' ',
                text: rest.to_string(),
            });
        }
    }
    if lines.len() > 500 {
        lines.truncate(500);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_status_marks() {
        let entries = parse_status(" M src/lib.rs\n?? new.txt\nA  added.rs\nR  old.rs -> new.rs\n");
        assert_eq!(entries.len(), 4);
        let find = |path: &str| entries.iter().find(|entry| entry.path == path).unwrap();
        assert_eq!(find("src/lib.rs").status, Some('M'));
        assert_eq!(find("new.txt").status, Some('?'));
        assert_eq!(find("added.rs").status, Some('A'));
        assert_eq!(find("new.rs").status, Some('R'));
    }

    #[test]
    fn git_context_is_graceful_outside_a_repo() {
        let dir = std::env::temp_dir().join(format!("tipple-git-ctx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let context = git_context(&dir);
        assert!(context.branch.is_none());
        assert_eq!(context.dirty, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_unified_diff_lines() {
        let text = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-old\n+new\n context\n";
        let lines = parse_diff(text);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].kind, '@');
        assert_eq!(lines[1].kind, '-');
        assert_eq!(lines[1].text, "old");
        assert_eq!(lines[2].kind, '+');
        assert_eq!(lines[2].text, "new");
        assert_eq!(lines[3].kind, ' ');
    }

    #[test]
    fn parses_hunk_lines_that_look_like_file_headers() {
        let text = "diff --git a/q.sql b/q.sql\nindex 1111111..2222222 100644\n--- a/q.sql\n+++ b/q.sql\n@@ -1,2 +1,2 @@\n--- old comment\n+++ new line\n select 1;\ndiff --git a/q.rs b/q.rs\n--- a/q.rs\n+++ b/q.rs\n@@ -1,1 +1,2 @@\n keep\n+++ extra\n";
        let lines = parse_diff(text);
        let rendered: Vec<(char, &str)> = lines
            .iter()
            .map(|line| (line.kind, line.text.as_str()))
            .collect();
        assert_eq!(
            rendered,
            vec![
                ('@', "@@ -1,2 +1,2 @@"),
                ('-', "-- old comment"),
                ('+', "++ new line"),
                (' ', "select 1;"),
                ('@', "@@ -1,1 +1,2 @@"),
                (' ', "keep"),
                ('+', "++ extra"),
            ]
        );
    }
}
