use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

pub const CONTEXT_LINES: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictHunk {
    pub start_line: usize,
    pub end_line: usize,
    pub ours_label: String,
    pub theirs_label: String,
    pub ours: Vec<String>,
    pub theirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictFile {
    pub path: String,
    pub hunks: Vec<ConflictHunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Resolution {
    Ours,
    Theirs,
    Union,
    Proposal { lines: Vec<String> },
}

impl Resolution {
    pub fn label(&self) -> String {
        match self {
            Self::Ours => "ours".to_string(),
            Self::Theirs => "theirs".to_string(),
            Self::Union => "union".to_string(),
            Self::Proposal { lines } => format!("proposal ({} lines)", lines.len()),
        }
    }

    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "ours" => Ok(Self::Ours),
            "theirs" => Ok(Self::Theirs),
            "union" => Ok(Self::Union),
            other => Err(format!(
                "unknown resolution {other:?}: use ours, theirs, or union"
            )),
        }
    }
}

pub fn has_conflict_markers(text: &str) -> bool {
    text.lines().any(|line| {
        line.starts_with("<<<<<<< ") || line.starts_with("<<<<<<<") && line.trim() == "<<<<<<<"
    })
}

fn is_marker(line: &str, marker: &str) -> bool {
    line.starts_with(marker)
        && (line.len() == marker.len() || line.as_bytes()[marker.len()] == b' ')
}

pub fn parse_conflicts(text: &str) -> Result<Vec<ConflictHunk>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut hunks = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index];
        if !is_marker(line, "<<<<<<<") {
            index += 1;
            continue;
        }
        let start_line = index + 1;
        let ours_label = line[7..].trim().to_string();
        index += 1;
        let mut ours = Vec::new();
        while index < lines.len()
            && !is_marker(lines[index], "=======")
            && !is_marker(lines[index], "|||||||")
        {
            ours.push(lines[index].to_string());
            index += 1;
        }
        if index < lines.len() && is_marker(lines[index], "|||||||") {
            index += 1;
            while index < lines.len() && !is_marker(lines[index], "=======") {
                index += 1;
            }
        }
        if index >= lines.len() || !is_marker(lines[index], "=======") {
            return Err(format!(
                "unterminated conflict starting at line {start_line}: missing ======= marker"
            ));
        }
        index += 1;
        let mut theirs = Vec::new();
        while index < lines.len() && !is_marker(lines[index], ">>>>>>>") {
            theirs.push(lines[index].to_string());
            index += 1;
        }
        if index >= lines.len() {
            return Err(format!(
                "unterminated conflict starting at line {start_line}: missing >>>>>>> marker"
            ));
        }
        let theirs_label = lines[index][7..].trim().to_string();
        let end_line = index + 1;
        index += 1;
        hunks.push(ConflictHunk {
            start_line,
            end_line,
            ours_label,
            theirs_label,
            ours,
            theirs,
        });
    }
    Ok(hunks)
}

pub fn conflicted_paths(cwd: &Path) -> Result<Vec<String>, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["diff", "--name-only", "--diff-filter=U"])
        .output()
        .map_err(|err| format!("failed to run git: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "git diff failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect())
}

pub fn list_conflicts(cwd: &Path) -> Result<Vec<ConflictFile>, String> {
    let mut files = Vec::new();
    for path in conflicted_paths(cwd)? {
        let full = cwd.join(&path);
        let text = std::fs::read_to_string(&full)
            .map_err(|err| format!("failed to read {}: {err}", full.display()))?;
        let hunks = parse_conflicts(&text)?;
        if !hunks.is_empty() {
            files.push(ConflictFile { path, hunks });
        }
    }
    Ok(files)
}

pub fn side_commits(cwd: &Path, path: &str, start_line: usize, end_line: usize) -> Vec<String> {
    if end_line < start_line {
        return Vec::new();
    }
    let range = format!("-L{start_line},{end_line}:{path}");
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["log", "-n", "3", "--format=%h %ad %s", "--date=short"])
        .arg(&range)
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

pub fn render_hunk(path: &str, hunk: &ConflictHunk, lines: &[&str], commits: &[String]) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "{}:{} ours={:?} theirs={:?}\n",
        path, hunk.start_line, hunk.ours_label, hunk.theirs_label
    ));
    let context_start = hunk.start_line.saturating_sub(1 + CONTEXT_LINES);
    for (offset, line) in lines
        .iter()
        .enumerate()
        .take(hunk.start_line - 1)
        .skip(context_start)
    {
        out.push_str(&format!("  {:>4} | {}\n", offset + 1, line));
    }
    for (offset, line) in hunk.ours.iter().enumerate() {
        out.push_str(&format!("  ours | {}\n", {
            let _ = offset;
            line
        }));
    }
    out.push_str("  ------\n");
    for line in &hunk.theirs {
        out.push_str(&format!(" theirs | {line}\n"));
    }
    let after = hunk.end_line;
    for (offset, line) in lines.iter().enumerate().skip(after).take(CONTEXT_LINES) {
        out.push_str(&format!("  {:>4} | {}\n", offset + 1, line));
    }
    if !commits.is_empty() {
        out.push_str("  recent commits on this range:\n");
        for commit in commits {
            out.push_str(&format!("    {commit}\n"));
        }
    }
    out
}

pub fn render_report(cwd: &Path, files: &[ConflictFile]) -> String {
    let mut out = String::new();
    for file in files {
        let full = cwd.join(&file.path);
        let text = std::fs::read_to_string(&full).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        out.push_str(&format!(
            "{} ({} conflict(s))\n",
            file.path,
            file.hunks.len()
        ));
        for hunk in &file.hunks {
            let commits = side_commits(cwd, &file.path, hunk.start_line, hunk.end_line);
            out.push_str(&render_hunk(&file.path, hunk, &lines, &commits));
        }
    }
    out
}

pub fn resolve_hunk(hunk: &ConflictHunk, resolution: &Resolution) -> Vec<String> {
    match resolution {
        Resolution::Ours => hunk.ours.clone(),
        Resolution::Theirs => hunk.theirs.clone(),
        Resolution::Union => {
            let mut out = hunk.ours.clone();
            for line in &hunk.theirs {
                if !out.contains(line) {
                    out.push(line.clone());
                }
            }
            out
        }
        Resolution::Proposal { lines } => lines.clone(),
    }
}

pub fn apply_resolution(
    path: &Path,
    text: &str,
    resolutions: &[Resolution],
) -> Result<(String, Vec<String>), String> {
    let hunks = parse_conflicts(text)?;
    if hunks.is_empty() {
        return Err(format!("{} has no conflict markers", path.display()));
    }
    if hunks.len() != resolutions.len() {
        return Err(format!(
            "{} has {} conflict(s) but {} resolution(s) were given",
            path.display(),
            hunks.len(),
            resolutions.len()
        ));
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut log = Vec::new();
    let mut cursor = 0usize;
    for (hunk, resolution) in hunks.iter().zip(resolutions) {
        let start = hunk.start_line - 1;
        out.extend(lines[cursor..start].iter().map(|line| line.to_string()));
        let chosen = resolve_hunk(hunk, resolution);
        log.push(format!(
            "{}:{} chose {} ({} lines, ours={} theirs={})",
            path.display(),
            hunk.start_line,
            resolution.label(),
            chosen.len(),
            hunk.ours.len(),
            hunk.theirs.len()
        ));
        out.extend(chosen);
        cursor = hunk.end_line;
    }
    out.extend(lines[cursor..].iter().map(|line| line.to_string()));
    let mut result = out.join("\n");
    if text.ends_with('\n') {
        result.push('\n');
    }
    if has_conflict_markers(&result) {
        return Err(format!(
            "{} still contains conflict markers after applying the resolution",
            path.display()
        ));
    }
    Ok((result, log))
}

pub fn crate_for_path(cwd: &Path, path: &str) -> Option<(String, std::path::PathBuf)> {
    let mut dir = cwd.join(path).parent()?.to_path_buf();
    loop {
        let manifest = dir.join("Cargo.toml");
        if manifest.is_file() {
            let text = std::fs::read_to_string(&manifest).ok()?;
            let mut in_package = false;
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with('[') {
                    in_package = trimmed == "[package]";
                    continue;
                }
                if in_package {
                    if let Some(rest) = trimmed.strip_prefix("name") {
                        if let Some(value) = rest.trim_start().strip_prefix('=') {
                            let name = value.trim().trim_matches('"').to_string();
                            if !name.is_empty() {
                                return Some((name, dir));
                            }
                        }
                    }
                }
            }
            return None;
        }
        if !dir.pop() {
            return None;
        }
    }
}

pub fn verify_command(cwd: &Path, path: &str) -> Option<(String, Vec<String>, std::path::PathBuf)> {
    let (name, dir) = crate_for_path(cwd, path)?;
    let args = vec![
        "check".to_string(),
        "-p".to_string(),
        name.clone(),
        "--message-format".to_string(),
        "short".to_string(),
    ];
    Some((name, args, dir))
}

pub fn verify(cwd: &Path, path: &str) -> String {
    match verify_command(cwd, path) {
        Some((name, args, dir)) => {
            match Command::new("cargo").args(&args).current_dir(&dir).output() {
                Ok(output) if output.status.success() => {
                    format!("verified: cargo check -p {name} passed")
                }
                Ok(output) => format!(
                    "verification failed: cargo check -p {name} exited with {}\n{}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr)
                        .lines()
                        .take(20)
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
                Err(err) => format!("verification failed: could not run cargo: {err}"),
            }
        }
        None => match Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["diff", "--check"])
            .output()
        {
            Ok(output) if output.status.success() => {
                "verified: git diff --check reports no whitespace errors".to_string()
            }
            Ok(output) => format!(
                "verification failed: git diff --check exited with {}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout).trim()
            ),
            Err(err) => format!("verification failed: could not run git: {err}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tipple-conflicts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        dir
    }

    fn make_conflict(dir: &Path, file: &str, base: &str, ours: &str, theirs: &str) {
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
        };
        std::fs::write(dir.join(file), base).unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "base"]);
        git(&["checkout", "-q", "-b", "other"]);
        std::fs::write(dir.join(file), theirs).unwrap();
        git(&["commit", "-q", "-am", "theirs"]);
        git(&["checkout", "-q", "main"]);
        std::fs::write(dir.join(file), ours).unwrap();
        git(&["commit", "-q", "-am", "ours"]);
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["merge", "other"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "merge should have conflicted");
    }

    #[test]
    fn parses_and_renders_a_real_conflict() {
        let dir = temp_repo("parse");
        make_conflict(
            &dir,
            "notes.txt",
            "alpha\nbeta\ngamma\n",
            "alpha\nours\n",
            "alpha\ntheirs\n",
        );
        let files = list_conflicts(&dir).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "notes.txt");
        let hunk = &files[0].hunks[0];
        assert_eq!(hunk.ours, vec!["ours".to_string()]);
        assert_eq!(hunk.theirs, vec!["theirs".to_string()]);
        let report = render_report(&dir, &files);
        assert!(report.contains("ours | ours"));
        assert!(report.contains("theirs | theirs"));
        assert!(report.contains("recent commits on this range"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn union_resolution_keeps_both_sides_without_duplicates() {
        let dir = temp_repo("union");
        make_conflict(
            &dir,
            "list.md",
            "header\n",
            "header\none\nshared\n",
            "header\ntwo\nshared\n",
        );
        let files = list_conflicts(&dir).unwrap();
        let path = dir.join(&files[0].path);
        let text = std::fs::read_to_string(&path).unwrap();
        let (resolved, log) = apply_resolution(&path, &text, &[Resolution::Union]).unwrap();
        assert_eq!(resolved, "header\none\ntwo\nshared\n");
        assert_eq!(log.len(), 1);
        assert!(log[0].contains("chose union"));
        assert!(!has_conflict_markers(&resolved));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ours_and_theirs_resolutions_pick_one_side() {
        let hunk = ConflictHunk {
            start_line: 2,
            end_line: 5,
            ours_label: "HEAD".to_string(),
            theirs_label: "origin/main".to_string(),
            ours: vec!["left".to_string()],
            theirs: vec!["right".to_string()],
        };
        assert_eq!(
            resolve_hunk(&hunk, &Resolution::Ours),
            vec!["left".to_string()]
        );
        assert_eq!(
            resolve_hunk(&hunk, &Resolution::Theirs),
            vec!["right".to_string()]
        );
        assert_eq!(
            resolve_hunk(
                &hunk,
                &Resolution::Proposal {
                    lines: vec!["custom".to_string()]
                }
            ),
            vec!["custom".to_string()]
        );
        assert!(Resolution::parse("bogus").is_err());
    }

    #[test]
    fn resolves_every_hunk_and_refuses_a_marker_left_behind() {
        let text = "one\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> other\ntwo\n<<<<<<< HEAD\nc\n=======\nd\n>>>>>>> other\nthree\n";
        let dir = temp_repo("multi");
        let path = dir.join("file.txt");
        std::fs::write(&path, text).unwrap();
        let (resolved, log) =
            apply_resolution(&path, text, &[Resolution::Ours, Resolution::Theirs]).unwrap();
        assert_eq!(resolved, "one\na\ntwo\nd\nthree\n");
        assert_eq!(log.len(), 2);
        let err = apply_resolution(&path, text, &[Resolution::Ours]).unwrap_err();
        assert!(err.contains("2 conflict(s)"));
        let with_marker =
            "one\n<<<<<<< HEAD\na\n=======\n<<<<<<< HEAD\nb\n>>>>>>> other\n>>>>>>> other\n";
        assert!(apply_resolution(&path, with_marker, &[Resolution::Theirs]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
