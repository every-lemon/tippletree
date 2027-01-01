use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_CONTEXT_FILES: usize = 4;
pub const MAX_FILE_BYTES: usize = 4096;
pub const MAX_FILE_LINES: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionContext {
    pub path: String,
    pub content: String,
}

pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let query: Vec<char> = query.to_ascii_lowercase().chars().collect();
    let candidate_lower: Vec<char> = candidate.to_ascii_lowercase().chars().collect();
    let mut query_index = 0usize;
    let mut score = 0i32;
    let mut last_match: Option<usize> = None;
    for (index, ch) in candidate_lower.iter().enumerate() {
        if query_index >= query.len() {
            break;
        }
        if *ch == query[query_index] {
            score += 10;
            if let Some(previous) = last_match {
                if index == previous + 1 {
                    score += 15;
                }
            }
            if index == 0 || candidate_lower[index - 1] == '/' || candidate_lower[index - 1] == '_'
            {
                score += 20;
            }
            last_match = Some(index);
            query_index += 1;
        }
    }
    if query_index == query.len() {
        score -= candidate.len() as i32 / 4;
        Some(score)
    } else {
        None
    }
}

pub fn fuzzy_filter(query: &str, files: &[String], limit: usize) -> Vec<String> {
    let mut scored: Vec<(i32, &String)> = files
        .iter()
        .filter_map(|file| fuzzy_score(query, file).map(|score| (score, file)))
        .collect();
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(right.1)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, file)| file.clone())
        .collect()
}

pub fn active_mention_token(input: &str) -> Option<(usize, String)> {
    let token_start = input
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map(|(index, ch)| index + ch.len_utf8())
        .unwrap_or(0);
    let token = &input[token_start..];
    token
        .strip_prefix('@')
        .map(|rest| (token_start, rest.to_string()))
}

pub fn replace_mention_token(input: &str, token_start: usize, replacement: &str) -> String {
    let mut out = String::new();
    out.push_str(&input[..token_start]);
    out.push('@');
    out.push_str(replacement);
    out.push(' ');
    out
}

pub fn extract_mentions(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for token in text.split_whitespace() {
        let candidate = token
            .trim_start_matches('@')
            .trim_end_matches([',', '.', ';', ':', ')', ']']);
        if token.starts_with('@')
            && !candidate.is_empty()
            && !found.contains(&candidate.to_string())
        {
            found.push(candidate.to_string());
        }
    }
    found
}

pub fn format_context(context: &[MentionContext]) -> String {
    if context.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n\n<file-context>\n");
    for entry in context {
        out.push_str(&format!("<file path=\"{}\">\n", entry.path));
        out.push_str(&entry.content);
        if !entry.content.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("</file>\n");
    }
    out.push_str("</file-context>");
    out
}

pub fn append_context(prompt: &str, context: &[MentionContext]) -> String {
    if context.is_empty() {
        return prompt.to_string();
    }
    format!("{}{}", prompt.trim_end(), format_context(context))
}

pub fn read_mention_file(cwd: &Path, relative: &str) -> Option<MentionContext> {
    let path = cwd.join(relative);
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut content = String::new();
    let mut truncated = false;
    for (index, line) in text.lines().enumerate() {
        if index >= MAX_FILE_LINES {
            truncated = true;
            break;
        }
        if content.len() + line.len() + 1 > MAX_FILE_BYTES {
            truncated = true;
            break;
        }
        content.push_str(line);
        content.push('\n');
    }
    if truncated {
        content.push_str("… (truncated)\n");
    }
    Some(MentionContext {
        path: relative.to_string(),
        content,
    })
}

pub fn is_image_path(path: &str) -> bool {
    let lower = path.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "webp")
}

pub fn image_attachment_paths(text: &str, cwd: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    for token in text.split_whitespace() {
        let candidate = token
            .trim_start_matches('@')
            .trim_matches(['"', '\''])
            .trim_end_matches([',', '.', ';', ':', ')', ']']);
        if candidate.is_empty() || !is_image_path(candidate) {
            continue;
        }
        let path = if Path::new(candidate).is_absolute() {
            PathBuf::from(candidate)
        } else {
            cwd.join(candidate)
        };
        if path.is_file() && !found.contains(&path) {
            found.push(path);
        }
    }
    found
}

pub fn resolve_mentions(prompt: &str, cwd: &Path) -> String {
    let mentions = extract_mentions(prompt);
    let mut context = Vec::new();
    for mention in mentions.into_iter().take(MAX_CONTEXT_FILES) {
        if mention.contains("..") || mention.starts_with('/') || is_image_path(&mention) {
            continue;
        }
        if let Some(entry) = read_mention_file(cwd, &mention) {
            context.push(entry);
        }
    }
    append_context(prompt, &context)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_score_matches_subsequences_and_rejects_misses() {
        assert!(fuzzy_score("st", "src/state.rs").is_some());
        assert!(fuzzy_score("zzz", "src/state.rs").is_none());
        assert!(fuzzy_score("", "anything").is_some());
        let better = fuzzy_score("ui", "src/ui.rs").unwrap();
        let worse = fuzzy_score("ui", "docs/guide/intro.md").unwrap();
        assert!(better > worse);
    }

    #[test]
    fn fuzzy_filter_ranks_and_caps_results() {
        let files: Vec<String> = vec![
            "src/ui.rs".to_string(),
            "src/state.rs".to_string(),
            "docs/ui-guide.md".to_string(),
            "README.md".to_string(),
        ];
        let results = fuzzy_filter("ui", &files, 2);
        assert_eq!(results.len(), 2);
        assert!(results[0].contains("ui"));
        assert!(fuzzy_filter("readme", &files, 5).contains(&"README.md".to_string()));
    }

    #[test]
    fn mention_token_detection_and_replacement() {
        assert_eq!(
            active_mention_token("look at @src/li"),
            Some((8, "src/li".to_string()))
        );
        assert_eq!(active_mention_token("no mention"), None);
        assert_eq!(active_mention_token("@"), Some((0, "".to_string())));
        let replaced = replace_mention_token("look at @src/li", 8, "src/lib.rs");
        assert_eq!(replaced, "look at @src/lib.rs ");
    }

    #[test]
    fn mention_token_handles_multibyte_input() {
        assert_eq!(active_mention_token("@é"), Some((0, "é".to_string())));
        assert_eq!(
            active_mention_token("look at @café/é"),
            Some((8, "café/é".to_string()))
        );
        assert_eq!(active_mention_token("café "), None);
        assert_eq!(active_mention_token("héllo"), None);
    }

    #[test]
    fn extract_mentions_dedupes_and_strips_punctuation() {
        let mentions = extract_mentions("check @src/a.rs, and @src/b.rs and @src/a.rs.");
        assert_eq!(
            mentions,
            vec!["src/a.rs".to_string(), "src/b.rs".to_string()]
        );
    }

    #[test]
    fn extracts_image_attachment_paths_and_skips_text_embedding() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-mention-images-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let mut png = vec![0u8; 24];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        fs::write(dir.join("shot.png"), &png).unwrap();
        let paths = image_attachment_paths("look at @shot.png please", &dir);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].ends_with("shot.png"));
        assert!(!resolve_mentions("look at @shot.png", &dir).contains("<file-context>"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn context_formatting_and_size_caps() {
        let context = vec![MentionContext {
            path: "a.txt".to_string(),
            content: "hello\n".to_string(),
        }];
        let prompt = append_context("read @a.txt", &context);
        assert!(prompt.contains("<file path=\"a.txt\">"));
        assert!(prompt.contains("hello"));
        assert!(prompt.starts_with("read @a.txt"));
        let dir = std::env::temp_dir().join(format!("tipple-mentions-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let big: String = (0..300).map(|i| format!("line {i}\n")).collect();
        std::fs::write(dir.join("big.txt"), big).unwrap();
        let resolved = resolve_mentions("see @big.txt", &dir);
        assert!(resolved.contains("truncated"));
        assert!(!resolved.contains("line 299"));
        assert!(!resolve_mentions("see @missing.txt", &dir).contains("<file-context>"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
