use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_MAX_CHARS: usize = 20_000;
pub const DEFAULT_HEAD_LINES: usize = 80;
pub const DEFAULT_TAIL_LINES: usize = 40;
pub const MAX_STORED_FILES: usize = 200;
pub const MAX_STORED_BYTES: u64 = 50_000_000;

static COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredOutput {
    pub id: String,
    pub path: PathBuf,
    pub chars: usize,
    pub lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressConfig {
    pub max_chars: usize,
    pub head_lines: usize,
    pub tail_lines: usize,
}

impl Default for CompressConfig {
    fn default() -> Self {
        Self {
            max_chars: DEFAULT_MAX_CHARS,
            head_lines: DEFAULT_HEAD_LINES,
            tail_lines: DEFAULT_TAIL_LINES,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OutputStore {
    root: PathBuf,
}

impl Default for OutputStore {
    fn default() -> Self {
        Self::default_state()
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn next_id() -> String {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("out-{stamp:x}-{counter:x}")
}

impl OutputStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn default_state() -> Self {
        let paths = tipple_config::paths();
        Self::new(paths.state_dir.join("tool-output"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path_for(&self, id: &str) -> Result<PathBuf, String> {
        if !valid_id(id) {
            return Err(format!("invalid tool output id: {id}"));
        }
        Ok(self.root.join(format!("{id}.txt")))
    }

    pub fn save(&self, text: &str) -> Result<StoredOutput, String> {
        fs::create_dir_all(&self.root).map_err(|err| format!("tool output io error: {err}"))?;
        let id = next_id();
        let path = self.root.join(format!("{id}.txt"));
        fs::write(&path, text).map_err(|err| format!("tool output write failed: {err}"))?;
        self.prune_to_limits(MAX_STORED_FILES, MAX_STORED_BYTES);
        Ok(StoredOutput {
            id,
            path,
            chars: text.chars().count(),
            lines: text.lines().count(),
        })
    }

    fn prune_to_limits(&self, max_files: usize, max_bytes: u64) -> usize {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return 0;
        };
        let mut files: Vec<(String, PathBuf, u64, SystemTime)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("txt") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|value| value.to_str()) else {
                continue;
            };
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
            files.push((id.to_string(), path, metadata.len(), modified));
        }
        if files.is_empty() {
            return 0;
        }
        files.sort_by(|left, right| left.3.cmp(&right.3).then_with(|| left.0.cmp(&right.0)));
        let mut total: u64 = files.iter().map(|(_, _, len, _)| *len).sum();
        let mut remaining = files.len();
        let mut removed = 0;
        for (_, path, len, _) in &files {
            if remaining <= max_files && total <= max_bytes {
                break;
            }
            if remaining <= 1 {
                break;
            }
            if fs::remove_file(path).is_ok() {
                remaining -= 1;
                total = total.saturating_sub(*len);
                removed += 1;
            }
        }
        removed
    }

    pub fn load(&self, id: &str) -> Result<String, String> {
        let path = self.path_for(id)?;
        fs::read_to_string(&path).map_err(|_| format!("no stored tool output with id {id}"))
    }

    pub fn list(&self) -> Vec<StoredOutput> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut stored = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("txt") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|value| value.to_str()) else {
                continue;
            };
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            stored.push(StoredOutput {
                id: id.to_string(),
                path,
                chars: text.chars().count(),
                lines: text.lines().count(),
            });
        }
        stored.sort_by(|left, right| left.id.cmp(&right.id));
        stored
    }
}

fn total_chars(text: &str) -> usize {
    text.chars().count()
}

fn take_head(lines: &[&str], max_lines: usize, max_chars: usize) -> (String, usize) {
    let mut out = String::new();
    let mut used = 0usize;
    let mut taken = 0usize;
    for line in lines {
        if taken >= max_lines {
            break;
        }
        let remaining = max_chars.saturating_sub(used);
        if remaining == 0 {
            break;
        }
        let line_chars = line.chars().count();
        let needed = if taken == 0 {
            line_chars
        } else {
            line_chars + 1
        };
        if needed <= remaining {
            if taken > 0 {
                out.push('\n');
                used += 1;
            }
            out.push_str(line);
            used += line_chars;
            taken += 1;
            continue;
        }
        if taken == 0 {
            out.push_str(&line.chars().take(remaining).collect::<String>());
            taken = 1;
        }
        break;
    }
    (out, taken)
}

fn take_tail(lines: &[&str], max_lines: usize, max_chars: usize) -> (String, usize) {
    let mut chunks: Vec<String> = Vec::new();
    let mut used = 0usize;
    for line in lines.iter().rev() {
        if chunks.len() >= max_lines {
            break;
        }
        let remaining = max_chars.saturating_sub(used);
        if remaining == 0 {
            break;
        }
        let line_chars = line.chars().count();
        let needed = if chunks.is_empty() {
            line_chars
        } else {
            line_chars + 1
        };
        if needed <= remaining {
            chunks.push((*line).to_string());
            used += needed;
            continue;
        }
        if chunks.is_empty() {
            let mut chars: Vec<char> = line.chars().collect();
            let start = chars.len().saturating_sub(remaining);
            chars.drain(..start);
            chunks.push(chars.into_iter().collect());
        }
        break;
    }
    let taken = chunks.len();
    chunks.reverse();
    (chunks.join("\n"), taken)
}

pub fn compress_output(text: &str, id: &str, config: &CompressConfig) -> String {
    let chars = total_chars(text);
    if config.max_chars == 0 || chars <= config.max_chars {
        return text.to_string();
    }
    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len();
    let head_budget = (config.max_chars * 6 / 10).max(1);
    let tail_budget = (config.max_chars * 4 / 10).max(1);
    let (head, head_taken) = take_head(&lines, config.head_lines, head_budget);
    let remaining: Vec<&str> = if total_lines > head_taken {
        lines[head_taken..].to_vec()
    } else {
        Vec::new()
    };
    let (tail, tail_taken) = if remaining.is_empty() {
        (String::new(), 0)
    } else {
        take_tail(&remaining, config.tail_lines, tail_budget)
    };
    let omitted_lines = total_lines.saturating_sub(head_taken + tail_taken);
    let shown_chars = total_chars(&head) + total_chars(&tail);
    let omitted_chars = chars.saturating_sub(shown_chars);
    let mut out = String::new();
    out.push_str(&head);
    if tail_taken == 0 && omitted_lines == 0 && omitted_chars > 0 {
        out.push_str(&format!("\n[... {omitted_chars} chars omitted ...]\n"));
    } else if omitted_lines > 0 || omitted_chars > 0 {
        out.push_str(&format!(
            "\n[... {omitted_lines} of {total_lines} lines ({omitted_chars} chars) omitted ...]\n"
        ));
    }
    if !tail.is_empty() {
        out.push_str(&tail);
        out.push('\n');
    }
    out.push_str(&format!(
        "[tool output compressed: {chars} chars, {total_lines} lines; full text saved as {id}. Use tool_output {{\"id\":\"{id}\",\"action\":\"grep\",\"pattern\":\"<pattern>\"}} to search it or tool_output {{\"id\":\"{id}\",\"action\":\"read\",\"offset\":<line>,\"limit\":<count>}} to read specific lines.]"
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-output-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn saves_and_loads_output() {
        let root = temp_root("save");
        let store = OutputStore::new(&root);
        let saved = store.save("line one\nline two\n").unwrap();
        assert!(saved.id.starts_with("out-"));
        assert_eq!(saved.lines, 2);
        assert_eq!(store.load(&saved.id).unwrap(), "line one\nline two\n");
        let listed = store.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, saved.id);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_traversal_ids() {
        let root = temp_root("traversal");
        let store = OutputStore::new(&root);
        assert!(store.load("../session.jsonl").is_err());
        assert!(store.load("out/other").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn short_output_is_untouched() {
        let config = CompressConfig::default();
        assert_eq!(compress_output("hello", "out-1", &config), "hello");
    }

    #[test]
    fn oversized_output_keeps_head_tail_and_pointer() {
        let text: String = (1..=5000)
            .map(|line| format!("output line number {line} with some padding text"))
            .collect::<Vec<String>>()
            .join("\n");
        let config = CompressConfig {
            max_chars: 2000,
            head_lines: 10,
            tail_lines: 5,
        };
        let compressed = compress_output(&text, "out-abc", &config);
        assert!(compressed.contains("output line number 1 "));
        assert!(compressed.contains("output line number 10 "));
        assert!(compressed.contains("output line number 5000 "));
        assert!(compressed.contains("omitted"));
        assert!(compressed.contains("out-abc"));
        assert!(compressed.contains("tool_output"));
        assert!(compressed.contains("\"action\":\"grep\",\"pattern\":\"<pattern>\""));
        assert!(compressed.contains("\"action\":\"read\",\"offset\":<line>,\"limit\":<count>"));
        assert!(compressed.chars().count() < text.chars().count());
        assert!(compressed.chars().count() <= config.max_chars + 600);
    }

    #[test]
    fn oversized_single_line_is_cut() {
        let text = "x".repeat(50_000);
        let config = CompressConfig {
            max_chars: 1000,
            head_lines: 10,
            tail_lines: 5,
        };
        let compressed = compress_output(&text, "out-big", &config);
        assert!(compressed.contains("out-big"));
        assert!(compressed.chars().count() < 2000);
    }

    #[test]
    fn prunes_oldest_outputs_when_count_limit_is_exceeded() {
        let root = temp_root("prune-count");
        let store = OutputStore::new(&root);
        let mut saved = Vec::new();
        for index in 0..5 {
            saved.push(store.save(&format!("output number {index}")).unwrap());
        }
        assert_eq!(store.list().len(), 5);
        let removed = store.prune_to_limits(2, u64::MAX);
        assert_eq!(removed, 3);
        let listed = store.list();
        assert_eq!(listed.len(), 2);
        let newest = saved.last().unwrap();
        assert!(listed.iter().any(|output| output.id == newest.id));
        assert!(store.load(&newest.id).is_ok());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prunes_oldest_outputs_by_total_bytes_and_keeps_one() {
        let root = temp_root("prune-bytes");
        let store = OutputStore::new(&root);
        for index in 0..4 {
            store.save(&format!("0123456789-{index}")).unwrap();
        }
        let removed = store.prune_to_limits(10, 25);
        assert_eq!(removed, 2);
        let listed = store.list();
        assert_eq!(listed.len(), 2);
        let remaining_bytes: u64 = listed
            .iter()
            .map(|output| fs::metadata(&output.path).unwrap().len())
            .sum();
        assert!(remaining_bytes <= 25);
        assert_eq!(store.prune_to_limits(10, 0), 1);
        assert_eq!(store.list().len(), 1);
        let _ = fs::remove_dir_all(&root);
    }
}
