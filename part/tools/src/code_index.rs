use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

use crate::ast::AstLanguage;
use crate::util::walk_files;

const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_INDEXED_FILES: usize = 5_000;
const TEXT_EXTENSIONS: [&str; 24] = [
    "rs", "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "py", "pyi", "go", "md", "toml",
    "json", "yaml", "yml", "sh", "css", "html", "sql", "txt", "cfg", "ini",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SymbolEntry {
    pub name: String,
    #[serde(default)]
    pub name_lower: String,
    pub kind: String,
    pub line: usize,
    pub container: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    #[serde(default)]
    pub path_lower: String,
    pub size: u64,
    pub modified: u64,
    pub symbols: Vec<SymbolEntry>,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CodeIndex {
    pub root: String,
    pub files: BTreeMap<String, FileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct RebuildStats {
    pub files_indexed: usize,
    pub files_skipped: usize,
    pub files_removed: usize,
    pub symbols: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchHit {
    pub path: String,
    pub line: usize,
    pub kind: String,
    pub name: String,
    pub score: i64,
    pub snippet: String,
}

fn is_indexable(path: &str) -> bool {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    TEXT_EXTENSIONS.contains(&extension.as_str())
}

fn symbol_kind(language: AstLanguage, node_kind: &str) -> Option<&'static str> {
    match (language, node_kind) {
        (AstLanguage::Rust, "function_item") => Some("function"),
        (AstLanguage::Rust, "struct_item") => Some("struct"),
        (AstLanguage::Rust, "enum_item") => Some("enum"),
        (AstLanguage::Rust, "trait_item") => Some("trait"),
        (AstLanguage::Rust, "impl_item") => Some("impl"),
        (AstLanguage::Rust, "const_item" | "static_item") => Some("constant"),
        (AstLanguage::Rust, "type_item") => Some("type"),
        (AstLanguage::Rust, "mod_item") => Some("module"),
        (AstLanguage::Rust, "macro_definition") => Some("macro"),
        (AstLanguage::TypeScript, "function_declaration" | "function") => Some("function"),
        (AstLanguage::TypeScript, "class_declaration" | "class") => Some("class"),
        (AstLanguage::TypeScript, "abstract_class_declaration") => Some("class"),
        (AstLanguage::TypeScript, "method_definition") => Some("method"),
        (AstLanguage::TypeScript, "interface_declaration") => Some("interface"),
        (AstLanguage::TypeScript, "type_alias_declaration") => Some("type"),
        (AstLanguage::TypeScript, "enum_declaration") => Some("enum"),
        (AstLanguage::TypeScript, "variable_declarator") => Some("variable"),
        (AstLanguage::Python, "function_definition") => Some("function"),
        (AstLanguage::Python, "class_definition") => Some("class"),
        (AstLanguage::Python, "decorated_definition") => None,
        (AstLanguage::Go, "function_declaration") => Some("function"),
        (AstLanguage::Go, "method_declaration") => Some("method"),
        (AstLanguage::Go, "type_spec") => Some("type"),
        _ => None,
    }
}

pub fn extract_symbols(path: &Path, content: &str) -> Vec<SymbolEntry> {
    let Some(language) = AstLanguage::from_path(path) else {
        return Vec::new();
    };
    let mut parser = Parser::new();
    if parser.set_language(&language.grammar(path)).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(content, None) else {
        return Vec::new();
    };
    let mut symbols = Vec::new();
    let mut stack: Vec<(Node, String)> = vec![(tree.root_node(), String::new())];
    while let Some((node, container)) = stack.pop() {
        let mut next_container = container.clone();
        if let Some(kind) = symbol_kind(language, node.kind()) {
            let name_node = node
                .child_by_field_name("name")
                .or_else(|| node.child_by_field_name("type"));
            if let Some(name_node) = name_node {
                let name = name_node
                    .utf8_text(content.as_bytes())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if !name.is_empty() {
                    symbols.push(SymbolEntry {
                        name_lower: name.to_ascii_lowercase(),
                        name: name.clone(),
                        kind: kind.to_string(),
                        line: node.start_position().row + 1,
                        container: if container.is_empty() {
                            None
                        } else {
                            Some(container.clone())
                        },
                    });
                    next_container = name;
                }
            }
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            stack.push((child, next_container.clone()));
        }
    }
    symbols.sort_by(|left, right| left.line.cmp(&right.line).then(left.name.cmp(&right.name)));
    symbols.dedup_by(|left, right| left.line == right.line && left.name == right.name);
    symbols
}

pub fn rebuild(root: &Path, previous: Option<&CodeIndex>) -> (CodeIndex, RebuildStats) {
    let mut index = CodeIndex {
        root: root.to_string_lossy().to_string(),
        files: BTreeMap::new(),
    };
    let mut stats = RebuildStats::default();
    for relative in walk_files(root) {
        if index.files.len() >= MAX_INDEXED_FILES {
            break;
        }
        let relative_text = relative.to_string_lossy().replace('\\', "/");
        if !is_indexable(&relative_text) {
            continue;
        }
        let full = root.join(&relative);
        let Ok(metadata) = fs::metadata(&full) else {
            continue;
        };
        if metadata.len() > MAX_FILE_BYTES {
            continue;
        }
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        if let Some(previous) = previous {
            if let Some(entry) = previous.files.get(&relative_text) {
                if entry.size == metadata.len() && entry.modified == modified {
                    stats.files_skipped += 1;
                    stats.symbols += entry.symbols.len();
                    index.files.insert(relative_text, entry.clone());
                    continue;
                }
            }
        }
        let Ok(content) = fs::read_to_string(&full) else {
            continue;
        };
        let symbols = extract_symbols(&full, &content);
        let lines = content.lines().map(str::to_string).collect();
        stats.files_indexed += 1;
        stats.symbols += symbols.len();
        index.files.insert(
            relative_text.clone(),
            FileEntry {
                path_lower: relative_text.to_ascii_lowercase(),
                path: relative_text,
                size: metadata.len(),
                modified,
                symbols,
                lines,
            },
        );
    }
    if let Some(previous) = previous {
        for path in previous.files.keys() {
            if !index.files.contains_key(path) {
                stats.files_removed += 1;
            }
        }
    }
    prepare_index(&mut index);
    (index, stats)
}

fn prepare_index(index: &mut CodeIndex) {
    for file in index.files.values_mut() {
        if file.path_lower.is_empty() {
            file.path_lower = file.path.to_ascii_lowercase();
        }
        for symbol in &mut file.symbols {
            if symbol.name_lower.is_empty() {
                symbol.name_lower = symbol.name.to_ascii_lowercase();
            }
        }
    }
}

pub fn search(index: &CodeIndex, query: &str, limit: usize) -> Vec<SearchHit> {
    let query_lower = query.trim().to_ascii_lowercase();
    if query_lower.is_empty() || limit == 0 {
        return Vec::new();
    }
    let terms: Vec<&str> = query_lower.split_whitespace().collect();
    let mut hits = Vec::new();
    for file in index.files.values() {
        let path_lower: std::borrow::Cow<'_, str> = if file.path_lower.is_empty() {
            std::borrow::Cow::Owned(file.path.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(file.path_lower.as_str())
        };
        for symbol in &file.symbols {
            let name: std::borrow::Cow<'_, str> = if symbol.name_lower.is_empty() {
                std::borrow::Cow::Owned(symbol.name.to_ascii_lowercase())
            } else {
                std::borrow::Cow::Borrowed(symbol.name_lower.as_str())
            };
            let base = if name.as_ref() == query_lower.as_str() {
                100
            } else if name.starts_with(&query_lower) {
                80
            } else if name.contains(&query_lower) {
                70
            } else if terms.iter().all(|term| name.contains(term)) {
                55
            } else {
                0
            };
            if base == 0 {
                continue;
            }
            let line_text = file
                .lines
                .get(symbol.line.saturating_sub(1))
                .cloned()
                .unwrap_or_default();
            hits.push(SearchHit {
                path: file.path.clone(),
                line: symbol.line,
                kind: format!("symbol/{}", symbol.kind),
                name: match &symbol.container {
                    Some(container) => format!("{container}::{}", symbol.name),
                    None => symbol.name.clone(),
                },
                score: base + 10,
                snippet: line_text.trim().chars().take(160).collect(),
            });
        }
        if path_lower.contains(&query_lower) || terms.iter().all(|term| path_lower.contains(term)) {
            let score = if path_lower.ends_with(&query_lower) {
                60
            } else {
                45
            };
            hits.push(SearchHit {
                path: file.path.clone(),
                line: 1,
                kind: "path".to_string(),
                name: file.path.clone(),
                score,
                snippet: file.path.clone(),
            });
        }
        for (line_index, line) in file.lines.iter().enumerate() {
            let lower = line.to_ascii_lowercase();
            if terms.iter().all(|term| lower.contains(term)) {
                hits.push(SearchHit {
                    path: file.path.clone(),
                    line: line_index + 1,
                    kind: "content".to_string(),
                    name: line.trim().chars().take(80).collect(),
                    score: 25,
                    snippet: line.trim().chars().take(160).collect(),
                });
            }
        }
    }
    hits.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then(left.path.cmp(&right.path))
            .then(left.line.cmp(&right.line))
            .then(left.kind.cmp(&right.kind))
    });
    hits.dedup_by(|left, right| {
        right.path == left.path && right.line == left.line && right.kind == left.kind
    });
    hits.truncate(limit);
    hits
}

pub fn cache_path(state_dir: &Path, root: &Path) -> PathBuf {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in root.to_string_lossy().as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    state_dir
        .join("code_index")
        .join(format!("{hash:016x}.json"))
}

pub fn load_index(path: &Path) -> Option<CodeIndex> {
    let text = fs::read_to_string(path).ok()?;
    let mut index: CodeIndex = serde_json::from_str(&text).ok()?;
    prepare_index(&mut index);
    Some(index)
}

pub fn save_index(path: &Path, index: &CodeIndex) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let text = serde_json::to_string(index).map_err(|err| err.to_string())?;
    fs::write(path, text).map_err(|err| err.to_string())
}

pub fn search_workspace(
    root: &Path,
    state_dir: &Path,
    query: &str,
    limit: usize,
    force_rebuild: bool,
) -> Result<(Vec<SearchHit>, RebuildStats), String> {
    let key = cache_path(state_dir, root);
    let previous = if force_rebuild {
        None
    } else {
        load_index(&key)
    };
    let (index, stats) = rebuild(root, previous.as_ref());
    let _ = save_index(&key, &index);
    let hits = search(&index, query, limit);
    Ok((hits, stats))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-code-index-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn write(root: &Path, relative: &str, content: &str) {
        let full = root.join(relative);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(full, content).unwrap();
    }

    #[test]
    fn extracts_symbols_for_all_supported_languages() {
        let rust = extract_symbols(
            Path::new("lib.rs"),
            "pub struct Engine {}\npub fn start() {}\nimpl Engine {\n    fn run(&self) {}\n}\n",
        );
        assert!(rust
            .iter()
            .any(|item| item.name == "Engine" && item.kind == "struct"));
        assert!(rust
            .iter()
            .any(|item| item.name == "start" && item.kind == "function"));
        assert!(rust
            .iter()
            .any(|item| item.name == "run" && item.container.as_deref() == Some("Engine")));
        let python = extract_symbols(
            Path::new("app.py"),
            "class Server:\n    def handle(self):\n        pass\n\ndef main():\n    pass\n",
        );
        assert!(python
            .iter()
            .any(|item| item.name == "Server" && item.kind == "class"));
        assert!(python
            .iter()
            .any(|item| item.name == "handle" && item.container.as_deref() == Some("Server")));
        let typescript = extract_symbols(
            Path::new("app.ts"),
            "export interface Config { port: number }\nexport function boot() {}\n",
        );
        assert!(typescript
            .iter()
            .any(|item| item.name == "Config" && item.kind == "interface"));
        assert!(typescript
            .iter()
            .any(|item| item.name == "boot" && item.kind == "function"));
        let go = extract_symbols(
            Path::new("main.go"),
            "package main\ntype Store struct{}\nfunc Open() {}\nfunc (s *Store) Close() {}\n",
        );
        assert!(go
            .iter()
            .any(|item| item.name == "Store" && item.kind == "type"));
        assert!(go
            .iter()
            .any(|item| item.name == "Open" && item.kind == "function"));
        assert!(go
            .iter()
            .any(|item| item.name == "Close" && item.kind == "method"));
    }

    #[test]
    fn search_ranks_symbols_then_paths_then_content() {
        let root = temp_dir("ranking");
        write(
            &root,
            "src/engine.rs",
            "pub struct Engine {}\npub fn parse_config() {}\nfn helper() {}\n",
        );
        write(&root, "docs/engine.md", "The engine reads configuration.\n");
        write(
            &root,
            "src/other.rs",
            "// parse_config is mentioned here\nfn other() {}\n",
        );
        let (index, stats) = rebuild(&root, None);
        assert_eq!(stats.files_indexed, 3);
        let hits = search(&index, "parse_config", 10);
        assert_eq!(hits[0].name, "parse_config");
        assert!(hits[0].kind.starts_with("symbol/"));
        assert_eq!(hits[0].path, "src/engine.rs");
        assert_eq!(hits[0].line, 2);
        let engine_hits = search(&index, "engine", 20);
        let symbol_hit = engine_hits
            .iter()
            .find(|hit| hit.kind.starts_with("symbol/"))
            .unwrap();
        let path_hit = engine_hits
            .iter()
            .find(|hit| hit.kind == "path" && hit.path == "docs/engine.md")
            .unwrap();
        let content_hit = engine_hits.iter().find(|hit| hit.kind == "content");
        assert!(symbol_hit.score > path_hit.score);
        if let Some(content_hit) = content_hit {
            assert!(path_hit.score > content_hit.score);
        }
        let limited = search(&index, "engine", 1);
        assert_eq!(limited.len(), 1);
        assert!(search(&index, "   ", 5).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rebuilds_incrementally_and_tracks_changes() {
        let root = temp_dir("incremental");
        write(&root, "src/app.py", "def first():\n    pass\n");
        write(&root, "src/util.py", "def helper():\n    pass\n");
        let (first_index, first_stats) = rebuild(&root, None);
        assert_eq!(first_stats.files_indexed, 2);
        assert_eq!(first_stats.files_skipped, 0);
        assert_eq!(first_stats.files_removed, 0);
        let (second_index, second_stats) = rebuild(&root, Some(&first_index));
        assert_eq!(second_stats.files_indexed, 0);
        assert_eq!(second_stats.files_skipped, 2);
        assert_eq!(second_stats.files_removed, 0);
        assert_eq!(second_index.files.len(), 2);
        write(
            &root,
            "src/app.py",
            "def first():\n    pass\n\ndef second():\n    pass\n",
        );
        fs::remove_file(root.join("src/util.py")).unwrap();
        let (third_index, third_stats) = rebuild(&root, Some(&second_index));
        assert_eq!(third_stats.files_indexed, 1);
        assert_eq!(third_stats.files_skipped, 0);
        assert_eq!(third_stats.files_removed, 1);
        assert!(!third_index.files.contains_key("src/util.py"));
        let symbols = &third_index.files["src/app.py"].symbols;
        assert!(symbols.iter().any(|symbol| symbol.name == "second"));
        let _ = fs::remove_dir_all(&root);
    }

    fn synthetic_index(files: usize, symbols_per_file: usize) -> CodeIndex {
        let mut index = CodeIndex {
            root: "/bench".to_string(),
            files: BTreeMap::new(),
        };
        for file in 0..files {
            let path = format!("src/module_{file}/handler.rs");
            let symbols = (0..symbols_per_file)
                .map(|symbol| {
                    let name = format!("alpha_handler_{file}_{symbol}");
                    SymbolEntry {
                        name_lower: name.to_ascii_lowercase(),
                        name,
                        kind: "function".to_string(),
                        line: symbol + 1,
                        container: Some(format!("Engine{file}")),
                    }
                })
                .collect();
            let lines = (0..symbols_per_file)
                .map(|line| format!("pub fn alpha_handler_{file}_{line}() {{}}"))
                .collect();
            index.files.insert(
                path.clone(),
                FileEntry {
                    path_lower: path.to_ascii_lowercase(),
                    path,
                    size: 128,
                    modified: 1,
                    symbols,
                    lines,
                },
            );
        }
        index
    }

    #[test]
    #[ignore]
    fn benchmark_search_scan() {
        let index = synthetic_index(2000, 25);
        let start = std::time::Instant::now();
        let mut hits = 0usize;
        for _ in 0..20 {
            hits += search(&index, "alpha", 20).len();
        }
        let elapsed = start.elapsed();
        println!(
            "benchmark_search_scan: 2000 files / 50000 symbols, 20 searches: {elapsed:?} ({:?}/search), hits {hits}",
            elapsed / 20
        );
    }

    #[test]
    fn precomputed_lowercase_is_populated_and_used() {
        let dir = temp_dir("lower");
        write(&dir, "src/Lib.rs", "pub fn MixedCase() {}\n");
        let (index, _) = rebuild(&dir, None);
        let file = index.files.get("src/Lib.rs").unwrap();
        assert_eq!(file.path_lower, "src/lib.rs");
        assert_eq!(file.symbols[0].name_lower, "mixedcase");
        let hits = search(&index, "mixedcase", 5);
        assert!(hits.iter().any(|hit| hit.name == "MixedCase"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_index_without_lowercase_fields_still_searches() {
        let dir = temp_dir("legacy");
        write(&dir, "src/legacy.rs", "pub fn LegacyName() {}\n");
        let state = temp_dir("legacy-state");
        let _ = search_workspace(&dir, &state, "legacy", 5, false).unwrap();
        let key = cache_path(&state, &dir);
        let text = fs::read_to_string(&key).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        for file in value["files"].as_object_mut().unwrap().values_mut() {
            file.as_object_mut().unwrap().remove("path_lower");
            for symbol in file["symbols"].as_array_mut().unwrap() {
                symbol.as_object_mut().unwrap().remove("name_lower");
            }
        }
        fs::write(&key, serde_json::to_string(&value).unwrap()).unwrap();
        let loaded = load_index(&key).unwrap();
        let file = loaded.files.get("src/legacy.rs").unwrap();
        assert_eq!(file.path_lower, "src/legacy.rs");
        let hits = search(&loaded, "legacyname", 5);
        assert!(hits.iter().any(|hit| hit.name == "LegacyName"));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&state);
    }

    #[test]
    fn caches_index_under_state_dir_keyed_by_root() {
        let root = temp_dir("cache");
        let state = temp_dir("state");
        write(&root, "src/lib.rs", "pub fn cached() {}\n");
        let (hits, stats) = search_workspace(&root, &state, "cached", 5, false).unwrap();
        assert_eq!(stats.files_indexed, 1);
        assert_eq!(hits[0].name, "cached");
        let key = cache_path(&state, &root);
        assert!(key.exists());
        let loaded = load_index(&key).unwrap();
        assert!(loaded.files.contains_key("src/lib.rs"));
        let (_, cached_stats) = search_workspace(&root, &state, "cached", 5, false).unwrap();
        assert_eq!(cached_stats.files_indexed, 0);
        assert_eq!(cached_stats.files_skipped, 1);
        let (_, forced_stats) = search_workspace(&root, &state, "cached", 5, true).unwrap();
        assert_eq!(forced_stats.files_indexed, 1);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&state);
    }
}
