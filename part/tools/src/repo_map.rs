use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

use crate::ast::AstLanguage;

const SKIPPED_DIRS: [&str; 12] = [
    ".git",
    "node_modules",
    "target",
    ".tipple",
    ".venv",
    "dist",
    "build",
    "vendor",
    "third_party",
    "__pycache__",
    ".next",
    ".cache",
];
const MAX_FILE_BYTES: u64 = 256 * 1024;
const MAX_FILES: usize = 2000;
const MAX_SYMBOLS_PER_FILE: usize = 200;
const DAMPING: f64 = 0.85;
const RANK_ITERATIONS: usize = 25;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapSymbol {
    pub name: String,
    pub kind: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapFile {
    pub path: String,
    pub language: String,
    pub symbols: Vec<MapSymbol>,
    pub deps: Vec<String>,
    pub dependents: Vec<String>,
    pub rank: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RepoMap {
    pub root: String,
    pub files: Vec<MapFile>,
    pub edges: usize,
}

impl RepoMap {
    pub fn total_symbols(&self) -> usize {
        self.files.iter().map(|file| file.symbols.len()).sum()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn format_text(&self, limit: usize, symbols_per_file: usize) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "repo map · {} files · {} symbols · {} links",
            self.files.len(),
            self.total_symbols(),
            self.edges
        ));
        if self.files.is_empty() {
            lines.push("  no supported source files found".to_string());
            return lines.join("\n");
        }
        let shown = limit.min(self.files.len());
        for (index, file) in self.files.iter().take(shown).enumerate() {
            lines.push(format!(
                "{:>3}. {} [{}] rank {:.4} · {} symbols · {} deps · {} dependents",
                index + 1,
                file.path,
                file.language,
                file.rank,
                file.symbols.len(),
                file.deps.len(),
                file.dependents.len()
            ));
            if symbols_per_file > 0 && !file.symbols.is_empty() {
                let rendered: Vec<String> = file
                    .symbols
                    .iter()
                    .take(symbols_per_file)
                    .map(|symbol| format!("{} {}:{}", symbol.kind, symbol.name, symbol.line))
                    .collect();
                let extra = file.symbols.len().saturating_sub(rendered.len());
                let suffix = if extra > 0 {
                    format!(" (+{extra} more)")
                } else {
                    String::new()
                };
                lines.push(format!("     {}{}", rendered.join("  "), suffix));
            }
            if !file.deps.is_empty() {
                let shown_deps: Vec<&str> = file.deps.iter().take(6).map(String::as_str).collect();
                let extra = file.deps.len().saturating_sub(shown_deps.len());
                let suffix = if extra > 0 {
                    format!(" (+{extra} more)")
                } else {
                    String::new()
                };
                lines.push(format!("     deps: {}{}", shown_deps.join(", "), suffix));
            }
        }
        if shown < self.files.len() {
            lines.push(format!(
                "  ... {} more files (raise --limit to see them)",
                self.files.len() - shown
            ));
        }
        lines.join("\n")
    }
}

enum DepQuery {
    Module {
        base: String,
        segments: Vec<String>,
        python: bool,
    },
    Candidates(Vec<String>),
    Relative {
        from_dir: String,
        spec: String,
    },
    GoPackage {
        import: String,
    },
}

struct ParsedFile {
    path: String,
    language: AstLanguage,
    symbols: Vec<MapSymbol>,
    queries: Vec<DepQuery>,
    go_dir: String,
}

pub fn build_repo_map(workspace: &Path) -> RepoMap {
    let root = workspace.to_path_buf();
    let crate_layout = CrateLayout::discover(&root);
    let mut relative_paths: Vec<String> = Vec::new();
    collect_source_files(&root, &root, &mut relative_paths);
    relative_paths.sort();
    relative_paths.dedup();
    relative_paths.truncate(MAX_FILES);

    let mut parsed: Vec<ParsedFile> = Vec::new();
    for relative in &relative_paths {
        let full = root.join(relative);
        let Ok(metadata) = fs::metadata(&full) else {
            continue;
        };
        if metadata.len() > MAX_FILE_BYTES {
            continue;
        }
        let Ok(source) = fs::read_to_string(&full) else {
            continue;
        };
        let Some(language) = AstLanguage::from_path(&full) else {
            continue;
        };
        let symbols = extract_symbols(&source, language, &full);
        let (dir, _) = split_relative(relative);
        let crate_base = crate_layout.base_for_file(relative);
        let queries = match language {
            AstLanguage::Rust => rust_dep_queries(&source, relative, &crate_base, &crate_layout),
            AstLanguage::TypeScript => typescript_dep_queries(&source, relative),
            AstLanguage::Python => python_dep_queries(&source, relative),
            AstLanguage::Go => go_dep_queries(&source),
        };
        parsed.push(ParsedFile {
            path: relative.clone(),
            language,
            symbols,
            queries,
            go_dir: dir,
        });
    }

    let known: BTreeSet<String> = parsed.iter().map(|file| file.path.clone()).collect();
    let go_dirs = collect_go_dirs(&parsed);

    let mut dep_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in &parsed {
        let mut deps: BTreeSet<String> = BTreeSet::new();
        for query in &file.queries {
            let targets: Vec<String> = match query {
                DepQuery::Module {
                    base,
                    segments,
                    python,
                } => {
                    let (extension, index) = if *python {
                        ("py", "__init__")
                    } else {
                        ("rs", "mod")
                    };
                    match resolve_module(&known, base, segments, extension, index) {
                        Some(target) => vec![target],
                        None => Vec::new(),
                    }
                }
                DepQuery::Candidates(candidates) => candidates
                    .iter()
                    .filter(|candidate| known.contains(*candidate))
                    .cloned()
                    .collect(),
                DepQuery::Relative { from_dir, spec } => {
                    match resolve_relative(&known, from_dir, spec) {
                        Some(target) => vec![target],
                        None => Vec::new(),
                    }
                }
                DepQuery::GoPackage { import } => resolve_go(&go_dirs, import),
            };
            for target in targets {
                if target != file.path {
                    deps.insert(target);
                }
            }
        }
        dep_map.insert(file.path.clone(), deps.into_iter().collect());
    }

    let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut edges = 0usize;
    for (path, deps) in &dep_map {
        edges += deps.len();
        for dep in deps {
            dependents
                .entry(dep.clone())
                .or_default()
                .push(path.clone());
        }
    }

    let names: Vec<String> = parsed.iter().map(|file| file.path.clone()).collect();
    let ranks = compute_ranks(&names, &dep_map);

    let mut files: Vec<MapFile> = parsed
        .iter()
        .enumerate()
        .map(|(index, file)| MapFile {
            path: file.path.clone(),
            language: file.language.id().to_string(),
            symbols: file.symbols.clone(),
            deps: dep_map.get(&file.path).cloned().unwrap_or_default(),
            dependents: dependents.get(&file.path).cloned().unwrap_or_default(),
            rank: ranks.get(index).copied().unwrap_or(0.0),
        })
        .collect();
    files.sort_by(|left, right| {
        right
            .rank
            .partial_cmp(&left.rank)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.path.cmp(&right.path))
    });

    RepoMap {
        root: root.to_string_lossy().to_string(),
        files,
        edges,
    }
}

struct CrateLayout {
    roots: Vec<String>,
    by_name: BTreeMap<String, String>,
}

impl CrateLayout {
    fn discover(workspace: &Path) -> Self {
        let mut roots = Vec::new();
        let mut stack = vec![(workspace.to_path_buf(), String::new())];
        while let Some((dir, relative)) = stack.pop() {
            if !relative.is_empty() && dir.join("Cargo.toml").is_file() {
                roots.push(relative.clone());
            }
            if relative.split('/').filter(|part| !part.is_empty()).count() >= 4 {
                continue;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.filter_map(|entry| entry.ok()) {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if SKIPPED_DIRS.contains(&name.as_ref()) || name.starts_with('.') {
                    continue;
                }
                let child = if relative.is_empty() {
                    name.to_string()
                } else {
                    format!("{relative}/{name}")
                };
                stack.push((path, child));
            }
        }
        roots.sort();
        let mut by_name = BTreeMap::new();
        for root in &roots {
            let manifest = workspace.join(root).join("Cargo.toml");
            let Ok(text) = fs::read_to_string(&manifest) else {
                continue;
            };
            let Some(name) = manifest_package_name(&text) else {
                continue;
            };
            by_name.insert(name.replace('-', "_"), root.clone());
        }
        Self { roots, by_name }
    }

    fn base_for_file(&self, file: &str) -> String {
        let mut dir = split_relative(file).0;
        loop {
            if self.roots.iter().any(|root| root == &dir) {
                return self.module_base(&dir);
            }
            if dir.is_empty() {
                return self.module_base("");
            }
            dir = parent_relative(&dir);
        }
    }

    fn module_base(&self, crate_root: &str) -> String {
        let src = join_relative(crate_root, "src");
        if self.roots.iter().any(|root| root == &src) || crate_root.is_empty() {
            src
        } else {
            crate_root.to_string()
        }
    }
}

fn manifest_package_name(text: &str) -> Option<String> {
    let mut in_package = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_package = trimmed == "[package]";
            continue;
        }
        if in_package {
            if let Some(rest) = trimmed.strip_prefix("name") {
                let rest = rest.trim_start();
                if let Some(value) = rest.strip_prefix('=') {
                    let value = value.trim().trim_matches('"').trim_matches('\'');
                    if !value.is_empty() {
                        return Some(value.to_string());
                    }
                }
            }
        }
    }
    None
}

fn collect_source_files(root: &Path, current: &Path, collected: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(current) else {
        return;
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if SKIPPED_DIRS.contains(&name.as_ref()) {
                continue;
            }
            collect_source_files(root, &path, collected);
        } else if file_type.is_file() {
            let supported = path
                .extension()
                .and_then(|value| value.to_str())
                .map(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "rs" | "ts"
                            | "tsx"
                            | "mts"
                            | "cts"
                            | "js"
                            | "jsx"
                            | "mjs"
                            | "cjs"
                            | "py"
                            | "pyi"
                            | "go"
                    )
                })
                .unwrap_or(false);
            if !supported {
                continue;
            }
            if let Ok(relative) = path.strip_prefix(root) {
                collected.push(relative_to_slash(relative));
            }
        }
    }
}

fn relative_to_slash(path: &Path) -> String {
    path.components()
        .filter_map(|component| component.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/")
}

fn collect_go_dirs(parsed: &[ParsedFile]) -> BTreeMap<String, Vec<String>> {
    let mut dirs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in parsed {
        if file.language == AstLanguage::Go {
            dirs.entry(file.go_dir.clone())
                .or_default()
                .push(file.path.clone());
        }
    }
    dirs
}

fn split_relative(path: &str) -> (String, String) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (dir.to_string(), name.to_string()),
        None => (String::new(), path.to_string()),
    }
}

fn parent_relative(dir: &str) -> String {
    match dir.rsplit_once('/') {
        Some((parent, _)) => parent.to_string(),
        None => String::new(),
    }
}

fn join_relative(base: &str, rest: &str) -> String {
    if base.is_empty() {
        rest.to_string()
    } else if rest.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{rest}")
    }
}

fn normalize_relative(from_dir: &str, spec: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !spec.starts_with('/') {
        for part in from_dir.split('/').filter(|part| !part.is_empty()) {
            parts.push(part.to_string());
        }
    }
    for part in spec.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.to_string()),
        }
    }
    parts.join("/")
}

fn resolve_module(
    known: &BTreeSet<String>,
    base: &str,
    segments: &[String],
    extension: &str,
    index: &str,
) -> Option<String> {
    if segments.is_empty() {
        return None;
    }
    for count in (1..=segments.len()).rev() {
        let joined = join_relative(base, &segments[..count].join("/"));
        if joined.is_empty() {
            continue;
        }
        let direct = format!("{joined}.{extension}");
        if known.contains(&direct) {
            return Some(direct);
        }
        let indexed = format!("{joined}/{index}.{extension}");
        if known.contains(&indexed) {
            return Some(indexed);
        }
    }
    None
}

fn resolve_relative(known: &BTreeSet<String>, from_dir: &str, spec: &str) -> Option<String> {
    let joined = normalize_relative(from_dir, spec);
    if joined.is_empty() {
        return None;
    }
    let mut candidates = vec![joined.clone()];
    if let Some(stem) = joined
        .strip_suffix(".js")
        .or_else(|| joined.strip_suffix(".jsx"))
        .or_else(|| joined.strip_suffix(".mjs"))
        .or_else(|| joined.strip_suffix(".cjs"))
    {
        candidates.push(format!("{stem}.ts"));
        candidates.push(format!("{stem}.tsx"));
    }
    for extension in ["ts", "tsx", "js", "jsx", "mjs", "cjs"] {
        candidates.push(format!("{joined}.{extension}"));
        candidates.push(format!("{joined}/index.{extension}"));
    }
    candidates
        .into_iter()
        .find(|candidate| known.contains(candidate))
}

fn resolve_go(dirs: &BTreeMap<String, Vec<String>>, import: &str) -> Vec<String> {
    let segments: Vec<&str> = import.split('/').filter(|part| !part.is_empty()).collect();
    if segments.is_empty() {
        return Vec::new();
    }
    let mut best: Option<(usize, String)> = None;
    for dir in dirs.keys() {
        let dir_segments: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
        if dir_segments.is_empty() || dir_segments.len() > segments.len() {
            continue;
        }
        if segments[segments.len() - dir_segments.len()..] != dir_segments[..] {
            continue;
        }
        let replace = match &best {
            Some((best_len, _)) => dir_segments.len() > *best_len,
            None => true,
        };
        if replace {
            best = Some((dir_segments.len(), dir.clone()));
        }
    }
    best.and_then(|(_, dir)| dirs.get(&dir).cloned())
        .unwrap_or_default()
}

fn compute_ranks(files: &[String], deps: &BTreeMap<String, Vec<String>>) -> Vec<f64> {
    let count = files.len();
    if count == 0 {
        return Vec::new();
    }
    let index: BTreeMap<&str, usize> = files
        .iter()
        .enumerate()
        .map(|(position, path)| (path.as_str(), position))
        .collect();
    let mut ranks = vec![1.0 / count as f64; count];
    for _ in 0..RANK_ITERATIONS {
        let mut next = vec![(1.0 - DAMPING) / count as f64; count];
        let mut dangling = 0.0;
        for (position, file) in files.iter().enumerate() {
            let Some(targets) = deps.get(file) else {
                dangling += ranks[position];
                continue;
            };
            let mut valid: Vec<usize> = targets
                .iter()
                .filter_map(|target| index.get(target.as_str()).copied())
                .collect();
            valid.sort_unstable();
            valid.dedup();
            if valid.is_empty() {
                dangling += ranks[position];
                continue;
            }
            let share = ranks[position] * DAMPING / valid.len() as f64;
            for target in valid {
                next[target] += share;
            }
        }
        let dangling_share = dangling * DAMPING / count as f64;
        for value in next.iter_mut() {
            *value += dangling_share;
        }
        ranks = next;
    }
    ranks
}

fn extract_symbols(source: &str, language: AstLanguage, path: &Path) -> Vec<MapSymbol> {
    let mut parser = Parser::new();
    if parser.set_language(&language.grammar(path)).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let mut symbols = Vec::new();
    collect_symbols(tree.root_node(), source.as_bytes(), language, &mut symbols);
    symbols.truncate(MAX_SYMBOLS_PER_FILE);
    symbols
}

fn collect_symbols(node: Node, source: &[u8], language: AstLanguage, symbols: &mut Vec<MapSymbol>) {
    if symbols.len() >= MAX_SYMBOLS_PER_FILE {
        return;
    }
    if let Some(kind) = symbol_kind(node, language) {
        if let Some(name_node) = symbol_name(node, language) {
            let name = name_node
                .utf8_text(source)
                .unwrap_or_default()
                .trim()
                .to_string();
            if !name.is_empty() {
                symbols.push(MapSymbol {
                    name,
                    kind,
                    line: node.start_position().row + 1,
                });
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_symbols(child, source, language, symbols);
    }
}

fn symbol_kind(node: Node, language: AstLanguage) -> Option<String> {
    let kind = match language {
        AstLanguage::Rust => match node.kind() {
            "function_item" => "fn",
            "struct_item" => "struct",
            "enum_item" => "enum",
            "trait_item" => "trait",
            "impl_item" => "impl",
            "const_item" => "const",
            "static_item" => "static",
            "type_item" => "type",
            "mod_item" => "mod",
            "macro_definition" => "macro",
            "union_item" => "union",
            _ => return None,
        },
        AstLanguage::TypeScript => match node.kind() {
            "function_declaration" => "function",
            "method_definition" => "method",
            "class_declaration" | "abstract_class_declaration" => "class",
            "interface_declaration" => "interface",
            "type_alias_declaration" => "type",
            "enum_declaration" => "enum",
            _ => return None,
        },
        AstLanguage::Python => match node.kind() {
            "function_definition" => "def",
            "class_definition" => "class",
            _ => return None,
        },
        AstLanguage::Go => match node.kind() {
            "function_declaration" => "func",
            "method_declaration" => "method",
            "type_spec" => "type",
            _ => return None,
        },
    };
    Some(kind.to_string())
}

fn symbol_name<'a>(node: Node<'a>, language: AstLanguage) -> Option<Node<'a>> {
    if language == AstLanguage::Rust && node.kind() == "impl_item" {
        return node
            .child_by_field_name("type")
            .or_else(|| node.child_by_field_name("trait"));
    }
    node.child_by_field_name("name")
}

fn rust_dep_queries(
    source: &str,
    relative: &str,
    crate_base: &str,
    layout: &CrateLayout,
) -> Vec<DepQuery> {
    let mut queries = Vec::new();
    let (dir, name) = split_relative(relative);
    let stem = name.trim_end_matches(".rs").to_string();
    let module_dir = if stem == "mod" || stem == "lib" || stem == "main" {
        dir.clone()
    } else {
        join_relative(&dir, &stem)
    };
    let mut buffer = String::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if buffer.is_empty() {
            if is_rust_use_start(trimmed) {
                buffer.push_str(trimmed);
                if trimmed.contains(';') {
                    rust_use_queries(&buffer, crate_base, &module_dir, layout, &mut queries);
                    buffer.clear();
                }
            } else if let Some(name) = rust_mod_declaration(trimmed) {
                queries.push(DepQuery::Candidates(vec![
                    format!("{}.rs", join_relative(&module_dir, &name)),
                    format!("{}/mod.rs", join_relative(&module_dir, &name)),
                ]));
            }
        } else {
            buffer.push(' ');
            buffer.push_str(trimmed);
            if trimmed.contains(';') {
                rust_use_queries(&buffer, crate_base, &module_dir, layout, &mut queries);
                buffer.clear();
            }
        }
    }
    queries
}

fn is_rust_use_start(trimmed: &str) -> bool {
    if trimmed.starts_with("use ") {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("pub") {
        let rest = rest.trim_start();
        if rest.starts_with("use ") {
            return true;
        }
        if let Some(rest) = rest.strip_prefix('(') {
            if let Some((_, after)) = rest.split_once(')') {
                if after.trim_start().starts_with("use ") {
                    return true;
                }
            }
        }
    }
    false
}

fn strip_rust_visibility(statement: &str) -> String {
    let trimmed = statement.trim();
    match trimmed.strip_prefix("pub") {
        Some(after) => {
            let after = after.trim_start();
            if after.starts_with('(') {
                match after.split_once(')') {
                    Some((_, tail)) => tail.trim_start().to_string(),
                    None => after.to_string(),
                }
            } else {
                after.to_string()
            }
        }
        None => trimmed.to_string(),
    }
}

fn rust_mod_declaration(trimmed: &str) -> Option<String> {
    if !trimmed.ends_with(';') || trimmed.contains('{') {
        return None;
    }
    let statement = strip_rust_visibility(trimmed.trim_end_matches(';'));
    let name = statement.strip_prefix("mod ")?.trim();
    if !name.is_empty() && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
        Some(name.to_string())
    } else {
        None
    }
}

fn rust_use_queries(
    statement: &str,
    crate_base: &str,
    module_dir: &str,
    layout: &CrateLayout,
    queries: &mut Vec<DepQuery>,
) {
    let cleaned = strip_rust_visibility(statement.trim().trim_end_matches(';'));
    let Some(rest) = cleaned.strip_prefix("use ") else {
        return;
    };
    for path in expand_rust_use_paths(rest.trim()) {
        let Some(head) = path.first() else {
            continue;
        };
        let head = head.as_str();
        let (base, segments) = match head {
            "crate" => (crate_base.to_string(), path[1..].to_vec()),
            "self" => (module_dir.to_string(), path[1..].to_vec()),
            "super" => {
                let mut steps = 0usize;
                let mut rest = path.as_slice();
                while let Some((first, tail)) = rest.split_first() {
                    if first == "super" {
                        steps += 1;
                        rest = tail;
                    } else {
                        break;
                    }
                }
                let mut base = module_dir.to_string();
                for _ in 0..steps {
                    base = parent_relative(&base);
                }
                (base, rest.to_vec())
            }
            _ => {
                if head == "std" || head == "core" || head == "alloc" || head == "proc_macro" {
                    continue;
                }
                let Some(crate_root) = layout.by_name.get(head) else {
                    continue;
                };
                let base = layout.module_base(crate_root);
                (base, path[1..].to_vec())
            }
        };
        if segments.is_empty() {
            continue;
        }
        queries.push(DepQuery::Module {
            base,
            segments,
            python: false,
        });
    }
}

fn expand_rust_use_paths(rest: &str) -> Vec<Vec<String>> {
    let mut paths = Vec::new();
    let (prefix, items) = match rest.split_once('{') {
        Some((prefix, tail)) => {
            let inside = tail.split('}').next().unwrap_or_default();
            (prefix.trim().trim_end_matches("::").trim(), Some(inside))
        }
        None => (rest, None),
    };
    let prefix_segments = split_rust_segments(prefix);
    match items {
        Some(inside) => {
            for item in inside.split(',') {
                let item = item.trim();
                if item.is_empty() {
                    continue;
                }
                let item = item.split(" as ").next().unwrap_or(item).trim();
                if item == "self" {
                    if !prefix_segments.is_empty() {
                        paths.push(prefix_segments.clone());
                    }
                    continue;
                }
                let mut combined = prefix_segments.clone();
                combined.extend(split_rust_segments(item));
                if !combined.is_empty() {
                    paths.push(combined);
                }
            }
        }
        None => {
            let replaced = rest.split(" as ").next().unwrap_or(rest).trim();
            let segments = split_rust_segments(replaced);
            if !segments.is_empty() {
                paths.push(segments);
            }
        }
    }
    paths
}

fn split_rust_segments(path: &str) -> Vec<String> {
    path.split("::")
        .map(|part| part.trim())
        .filter(|part| !part.is_empty() && *part != "*")
        .map(str::to_string)
        .collect()
}

fn typescript_dep_queries(source: &str, relative: &str) -> Vec<DepQuery> {
    let (dir, _) = split_relative(relative);
    let mut queries = Vec::new();
    let pattern = Regex::new(r#"(?:from|import)\s*\(?\s*['"]([^'"]+)['"]"#)
        .ok()
        .into_iter()
        .flat_map(|regex| {
            regex
                .captures_iter(source)
                .filter_map(|caps| caps.get(1).map(|m| m.as_str().to_string()))
                .collect::<Vec<_>>()
        })
        .chain(
            Regex::new(r#"require\s*\(\s*['"]([^'"]+)['"]\s*\)"#)
                .ok()
                .into_iter()
                .flat_map(|regex| {
                    regex
                        .captures_iter(source)
                        .filter_map(|caps| caps.get(1).map(|m| m.as_str().to_string()))
                        .collect::<Vec<_>>()
                }),
        );
    for spec in pattern {
        if spec.starts_with('.') {
            queries.push(DepQuery::Relative {
                from_dir: dir.clone(),
                spec,
            });
        }
    }
    queries
}

fn python_dep_queries(source: &str, relative: &str) -> Vec<DepQuery> {
    let (dir, _) = split_relative(relative);
    let mut queries = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("from ") {
            let Some((module, imported)) = rest.split_once(" import") else {
                continue;
            };
            let module = module.trim();
            let dots = module.chars().take_while(|ch| *ch == '.').count();
            let remainder = module[dots..].trim();
            let segments: Vec<String> = if remainder.is_empty() {
                Vec::new()
            } else {
                remainder.split('.').map(str::to_string).collect()
            };
            let base = if dots > 0 {
                let mut base = dir.clone();
                for _ in 0..dots.saturating_sub(1) {
                    base = parent_relative(&base);
                }
                base
            } else {
                String::new()
            };
            let names = python_imported_names(imported);
            let mut modules: Vec<Vec<String>> = Vec::new();
            if !segments.is_empty() {
                modules.push(segments.clone());
            }
            for name in names {
                if name == "*" {
                    continue;
                }
                let mut combined = segments.clone();
                combined.push(name);
                modules.push(combined);
            }
            for module_segments in modules {
                if module_segments.is_empty() {
                    continue;
                }
                queries.push(DepQuery::Module {
                    base: base.clone(),
                    segments: module_segments,
                    python: true,
                });
            }
        } else if let Some(rest) = trimmed.strip_prefix("import ") {
            for module in rest.split(',') {
                let module = module.trim().split(" as ").next().unwrap_or("").trim();
                if module.is_empty() {
                    continue;
                }
                let segments: Vec<String> = module.split('.').map(str::to_string).collect();
                queries.push(DepQuery::Module {
                    base: String::new(),
                    segments,
                    python: true,
                });
            }
        }
    }
    queries
}

fn python_imported_names(imported: &str) -> Vec<String> {
    let cleaned = imported
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim();
    cleaned
        .split(',')
        .map(|item| item.trim().split(" as ").next().unwrap_or("").trim())
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

fn go_dep_queries(source: &str) -> Vec<DepQuery> {
    let mut queries = Vec::new();
    let mut in_block = false;
    for line in source.lines() {
        let trimmed = line.trim();
        if in_block {
            if let Some(import) = quoted_import(trimmed) {
                queries.push(DepQuery::GoPackage { import });
            }
            if trimmed.starts_with(')') {
                in_block = false;
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("import") {
            let rest = rest.trim();
            if rest.starts_with('(') {
                in_block = true;
            } else if let Some(import) = quoted_import(rest) {
                queries.push(DepQuery::GoPackage { import });
            }
        }
    }
    queries
}

fn quoted_import(text: &str) -> Option<String> {
    let start = text.find('"')?;
    let rest = &text[start + 1..];
    let end = rest.find('"')?;
    let value = &rest[..end];
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tipple-map-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(root: &Path, relative: &str, content: &str) {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn rust_map_resolves_modules_and_ranks_dependencies() {
        let dir = temp_dir("rust");
        write(
            &dir,
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        );
        write(
            &dir,
            "src/main.rs",
            "mod util;\nuse crate::util::run;\n\nfn main() {\n    run();\n}\n",
        );
        write(&dir, "src/util.rs", "pub fn run() {}\npub struct Helper;\n");
        write(&dir, "src/extra/mod.rs", "pub fn helper() {}\n");
        write(
            &dir,
            "src/extra_use.rs",
            "use crate::extra::helper;\nuse std::fmt;\n",
        );
        let map = build_repo_map(&dir);
        let paths: Vec<&str> = map.files.iter().map(|file| file.path.as_str()).collect();
        assert!(paths.contains(&"src/main.rs"));
        assert!(paths.contains(&"src/util.rs"));
        assert!(paths.contains(&"src/extra/mod.rs"));
        let main = map
            .files
            .iter()
            .find(|file| file.path == "src/main.rs")
            .unwrap();
        assert_eq!(main.deps, vec!["src/util.rs".to_string()]);
        let util = map
            .files
            .iter()
            .find(|file| file.path == "src/util.rs")
            .unwrap();
        assert_eq!(util.dependents, vec!["src/main.rs".to_string()]);
        let extra = map
            .files
            .iter()
            .find(|file| file.path == "src/extra/mod.rs")
            .unwrap();
        assert_eq!(extra.dependents, vec!["src/extra_use.rs".to_string()]);
        let extra_use = map
            .files
            .iter()
            .find(|file| file.path == "src/extra_use.rs")
            .unwrap();
        assert_eq!(extra_use.deps, vec!["src/extra/mod.rs".to_string()]);
        assert!(util.rank > main.rank);
        let names: Vec<&str> = util
            .symbols
            .iter()
            .map(|symbol| symbol.name.as_str())
            .collect();
        assert!(names.contains(&"run"));
        assert!(names.contains(&"Helper"));
        assert_eq!(map.edges, 2);
        let text = map.format_text(10, 4);
        assert!(text.contains("src/util.rs"));
        assert!(text.contains("fn run:1"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn typescript_python_and_go_dependencies_resolve() {
        let dir = temp_dir("multi");
        write(
            &dir,
            "web/app.ts",
            "import { helper } from './lib/helper';\nexport function main() {}\n",
        );
        write(&dir, "web/lib/helper.ts", "export function helper() {}\n");
        write(
            &dir,
            "py/main.py",
            "from .pkg import util\n\ndef entry():\n    pass\n",
        );
        write(&dir, "py/pkg/util.py", "def compute():\n    return 1\n");
        write(&dir, "go.mod", "module example.com/demo\n");
        write(
            &dir,
            "cmd/main.go",
            "package main\nimport \"example.com/demo/pkg/util\"\nfunc main() { util.Run() }\n",
        );
        write(&dir, "pkg/util/util.go", "package util\nfunc Run() {}\n");
        let map = build_repo_map(&dir);
        let app = map
            .files
            .iter()
            .find(|file| file.path == "web/app.ts")
            .unwrap();
        assert_eq!(app.deps, vec!["web/lib/helper.ts".to_string()]);
        let main_py = map
            .files
            .iter()
            .find(|file| file.path == "py/main.py")
            .unwrap();
        assert_eq!(main_py.deps, vec!["py/pkg/util.py".to_string()]);
        let go_main = map
            .files
            .iter()
            .find(|file| file.path == "cmd/main.go")
            .unwrap();
        assert!(go_main.deps.contains(&"pkg/util/util.go".to_string()));
        let helper = map
            .files
            .iter()
            .find(|file| file.path == "web/lib/helper.ts")
            .unwrap();
        assert!(helper
            .symbols
            .iter()
            .any(|symbol| symbol.name == "helper" && symbol.kind == "function"));
        let util = map
            .files
            .iter()
            .find(|file| file.path == "pkg/util/util.go")
            .unwrap();
        assert!(util
            .symbols
            .iter()
            .any(|symbol| symbol.name == "Run" && symbol.kind == "func"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_round_trips_and_empty_workspace_is_reported() {
        let dir = temp_dir("empty");
        let map = build_repo_map(&dir);
        assert!(map.files.is_empty());
        assert!(map.format_text(10, 4).contains("no supported source files"));
        let json = map.to_json();
        let parsed: RepoMap = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, map);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn map_skips_symlinks_out_of_the_workspace() {
        let base = temp_dir("symlink");
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&outside).unwrap();
        write(&workspace, "lib.rs", "pub fn inside() {}\n");
        write(&outside, "secret.rs", "pub fn outside_only() {}\n");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, workspace.join("extra")).unwrap();
            std::os::unix::fs::symlink(outside.join("secret.rs"), workspace.join("alias.rs"))
                .unwrap();
        }
        let map = build_repo_map(&workspace);
        assert_eq!(
            map.files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            vec!["lib.rs"]
        );
        let _ = fs::remove_dir_all(&base);
    }
}
