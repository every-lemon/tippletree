use std::fs;
use std::path::Path;

use glob::Pattern;
use regex::RegexBuilder;

pub const MAX_SEARCH_RESULTS: usize = 200;
pub const MAX_SNIPPET_CHARS: usize = 160;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    pub path: String,
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchGroup {
    pub path: String,
    pub matches: Vec<SearchMatch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchOutput {
    pub matches: Vec<SearchMatch>,
    pub truncated: bool,
    pub error: Option<String>,
}

pub fn search_workspace(
    cwd: &Path,
    query: &str,
    include_glob: &str,
    case_sensitive: bool,
    limit: usize,
) -> SearchOutput {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return SearchOutput {
            matches: Vec::new(),
            truncated: false,
            error: None,
        };
    }
    let regex = match RegexBuilder::new(trimmed)
        .case_insensitive(!case_sensitive)
        .build()
    {
        Ok(regex) => regex,
        Err(err) => {
            return SearchOutput {
                matches: Vec::new(),
                truncated: false,
                error: Some(format!("invalid pattern: {err}")),
            }
        }
    };
    let glob_text = include_glob.trim();
    let glob_filter = if glob_text.is_empty() {
        None
    } else {
        match Pattern::new(glob_text) {
            Ok(pattern) => Some(pattern),
            Err(err) => {
                return SearchOutput {
                    matches: Vec::new(),
                    truncated: false,
                    error: Some(format!("invalid glob: {err}")),
                }
            }
        }
    };
    let files = crate::workspace::find_files(cwd, crate::workspace::MAX_WORKSPACE_FILES);
    let mut matches = Vec::new();
    let mut truncated = false;
    'files: for file in files {
        let relative = Path::new(&file);
        if let Some(pattern) = &glob_filter {
            let matched = pattern.matches_path(relative)
                || relative
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| pattern.matches(name))
                    .unwrap_or(false);
            if !matched {
                continue;
            }
        }
        let full = cwd.join(relative);
        let Ok(content) = fs::read_to_string(&full) else {
            continue;
        };
        for (index, line) in content.lines().enumerate() {
            if regex.is_match(line) {
                if matches.len() >= limit {
                    truncated = true;
                    break 'files;
                }
                matches.push(SearchMatch {
                    path: file.clone(),
                    line: index + 1,
                    text: snippet(line),
                });
            }
        }
    }
    SearchOutput {
        matches,
        truncated,
        error: None,
    }
}

fn snippet(line: &str) -> String {
    let collapsed: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_SNIPPET_CHARS {
        collapsed
    } else {
        let mut short: String = collapsed.chars().take(MAX_SNIPPET_CHARS).collect();
        short.push('…');
        short
    }
}

pub fn group_matches(matches: &[SearchMatch]) -> Vec<SearchGroup> {
    let mut groups: Vec<SearchGroup> = Vec::new();
    for item in matches {
        match groups.last_mut() {
            Some(group) if group.path == item.path => group.matches.push(item.clone()),
            _ => groups.push(SearchGroup {
                path: item.path.clone(),
                matches: vec![item.clone()],
            }),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_workspace(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-search-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("src/lib.rs"),
            "fn alpha() {}\nlet needle = 1;\nNEEDLE in caps\n",
        )
        .unwrap();
        fs::write(dir.join("README.md"), "needle in docs\n").unwrap();
        fs::write(dir.join("src/other.txt"), "nothing here\n").unwrap();
        dir
    }

    #[test]
    fn groups_matches_by_file_with_line_numbers() {
        let dir = temp_workspace("group");
        let output = search_workspace(&dir, "needle", "", false, MAX_SEARCH_RESULTS);
        assert!(output.error.is_none());
        assert!(!output.truncated);
        assert_eq!(output.matches.len(), 3);
        let groups = group_matches(&output.matches);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].path, "README.md");
        assert_eq!(groups[0].matches[0].line, 1);
        assert_eq!(groups[1].path, "src/lib.rs");
        assert_eq!(groups[1].matches.len(), 2);
        assert_eq!(groups[1].matches[0].line, 2);
        assert_eq!(groups[1].matches[1].line, 3);
        assert_eq!(groups[1].matches[0].text, "let needle = 1;");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn case_sensitivity_and_glob_filters_apply() {
        let dir = temp_workspace("filters");
        let sensitive = search_workspace(&dir, "needle", "", true, MAX_SEARCH_RESULTS);
        assert_eq!(sensitive.matches.len(), 2);
        let globbed = search_workspace(&dir, "needle", "*.rs", false, MAX_SEARCH_RESULTS);
        assert_eq!(globbed.matches.len(), 2);
        assert!(globbed.matches.iter().all(|item| item.path == "src/lib.rs"));
        let dir_glob = search_workspace(&dir, "needle", "src/*", false, MAX_SEARCH_RESULTS);
        assert_eq!(dir_glob.matches.len(), 2);
        let no_match = search_workspace(&dir, "needle", "*.md", true, MAX_SEARCH_RESULTS);
        assert_eq!(no_match.matches.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn caps_results_and_marks_more() {
        let dir = temp_workspace("cap");
        let big: String = (0..30).map(|index| format!("needle {index}\n")).collect();
        fs::write(dir.join("src/big.txt"), big).unwrap();
        let output = search_workspace(&dir, "needle", "src/big.txt", true, 5);
        assert_eq!(output.matches.len(), 5);
        assert!(output.truncated);
        let full = search_workspace(&dir, "needle", "src/big.txt", true, 100);
        assert_eq!(full.matches.len(), 30);
        assert!(!full.truncated);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_pattern_reports_error_without_panicking() {
        let dir = temp_workspace("bad");
        let output = search_workspace(&dir, "([", "", false, MAX_SEARCH_RESULTS);
        assert!(output.matches.is_empty());
        assert!(output.error.is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}

pub fn search_semantic(cwd: &Path, query: &str, limit: usize) -> SearchOutput {
    let config = tipple_config::load()
        .map(|config| config.semantic_search)
        .unwrap_or_default();
    let state_dir = tipple_config::paths().state_dir;
    match tipple_tools::semantic::search(
        cwd,
        &state_dir,
        &config,
        query,
        Some(limit.clamp(1, 50)),
        false,
        None,
    ) {
        Ok(outcome) => SearchOutput {
            matches: outcome
                .hits
                .iter()
                .map(|hit| SearchMatch {
                    path: hit.path.clone(),
                    line: hit.start_line,
                    text: format!("{}  · {}", hit.snippet, hit.reason),
                })
                .collect(),
            truncated: false,
            error: None,
        },
        Err(err) => SearchOutput {
            matches: Vec::new(),
            truncated: false,
            error: Some(err.to_string()),
        },
    }
}
