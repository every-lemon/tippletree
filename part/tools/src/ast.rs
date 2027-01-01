use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tree_sitter::{Language, Parser, Query, QueryCursor, StreamingIterator};

const SKIPPED_DIRS: [&str; 5] = [".git", "node_modules", "target", ".tipple", ".venv"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AstLanguage {
    Rust,
    TypeScript,
    Python,
    Go,
}

impl AstLanguage {
    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())?
            .to_ascii_lowercase();
        match extension.as_str() {
            "rs" => Some(Self::Rust),
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Some(Self::TypeScript),
            "py" | "pyi" => Some(Self::Python),
            "go" => Some(Self::Go),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::TypeScript => "typescript",
            Self::Python => "python",
            Self::Go => "go",
        }
    }

    pub fn identifier_query(self) -> &'static str {
        match self {
            Self::Rust => "(identifier) @id",
            Self::TypeScript => "(identifier) @id",
            Self::Python => "(identifier) @id",
            Self::Go => "(identifier) @id",
        }
    }

    pub(crate) fn grammar(self, path: &Path) -> Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::TypeScript => {
                let extension = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if extension == "tsx" || extension == "jsx" {
                    tree_sitter_typescript::LANGUAGE_TSX.into()
                } else {
                    tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
                }
            }
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AstMatch {
    pub capture: String,
    pub kind: String,
    pub text: String,
    pub line: usize,
    pub column: usize,
    pub start_byte: usize,
    pub end_byte: usize,
}

fn parse(source: &str, language: AstLanguage, path: &Path) -> Result<tree_sitter::Tree, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&language.grammar(path))
        .map_err(|err| format!("cannot load {} grammar: {err}", language.id()))?;
    parser
        .parse(source, None)
        .ok_or_else(|| "tree-sitter failed to parse source".to_string())
}

pub fn query_matches(source: &str, path: &Path, query_text: &str) -> Result<Vec<AstMatch>, String> {
    let language = AstLanguage::from_path(path)
        .ok_or_else(|| format!("unsupported language for {}", path.display()))?;
    let tree = parse(source, language, path)?;
    let grammar = language.grammar(path);
    let query =
        Query::new(&grammar, query_text).map_err(|err| format!("invalid query: {err:?}"))?;
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
    let mut results = Vec::new();
    while let Some(item) = matches.next() {
        for capture in item.captures {
            let node = capture.node;
            let text = node
                .utf8_text(source.as_bytes())
                .unwrap_or_default()
                .to_string();
            let position = node.start_position();
            results.push(AstMatch {
                capture: names
                    .get(capture.index as usize)
                    .map(|name| (*name).to_string())
                    .unwrap_or_default(),
                kind: node.kind().to_string(),
                text,
                line: position.row + 1,
                column: position.column + 1,
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
            });
        }
    }
    Ok(results)
}

fn walk_files(root: &Path, current: &Path, collected: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(current) else {
        return;
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        let Ok(metadata) = fs::metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if SKIPPED_DIRS.contains(&name.as_ref()) {
                continue;
            }
            walk_files(root, &path, collected);
        } else if metadata.is_file() {
            if let Ok(relative) = path.strip_prefix(root) {
                collected.push(relative.to_path_buf());
            }
        }
    }
}

pub fn target_files(
    workspace: &Path,
    path: Option<&Path>,
    glob_pattern: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    let pattern = match glob_pattern
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(text) => Some(glob::Pattern::new(text).map_err(|err| format!("invalid glob: {err}"))?),
        None => None,
    };
    let mut candidates = Vec::new();
    match path {
        Some(target) if target.is_file() => {
            if AstLanguage::from_path(target).is_none() {
                return Err(format!("unsupported language for {}", target.display()));
            }
            candidates.push(target.to_path_buf());
        }
        Some(target) if target.is_dir() => {
            let mut relative_files = Vec::new();
            walk_files(target, target, &mut relative_files);
            for relative in relative_files {
                candidates.push(target.join(relative));
            }
        }
        Some(target) => return Err(format!("path not found: {}", target.display())),
        None => {
            let mut relative_files = Vec::new();
            walk_files(workspace, workspace, &mut relative_files);
            for relative in relative_files {
                candidates.push(workspace.join(relative));
            }
        }
    }
    let mut targets = Vec::new();
    for candidate in candidates {
        if AstLanguage::from_path(&candidate).is_none() {
            continue;
        }
        if let Some(pattern) = &pattern {
            let relative = candidate
                .strip_prefix(workspace)
                .unwrap_or(&candidate)
                .to_string_lossy()
                .replace('\\', "/");
            if !pattern.matches(&relative) && !pattern.matches(&candidate.to_string_lossy()) {
                continue;
            }
        }
        targets.push(candidate);
    }
    targets.sort();
    Ok(targets)
}

pub fn structural_search(
    workspace: &Path,
    query_text: &str,
    path: Option<&Path>,
    glob_pattern: Option<&str>,
) -> Result<Value, String> {
    let targets = target_files(workspace, path, glob_pattern)?;
    let mut matches = Vec::new();
    let mut files_scanned = 0usize;
    let mut errors = Vec::new();
    let mut truncated = false;
    for path in targets {
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        files_scanned += 1;
        match query_matches(&source, &path, query_text) {
            Ok(items) => {
                for item in items {
                    if matches.len() >= 400 {
                        truncated = true;
                        break;
                    }
                    matches.push(json!({
                        "file": path.strip_prefix(workspace).unwrap_or(&path).to_string_lossy().replace('\\', "/"),
                        "line": item.line,
                        "column": item.column,
                        "capture": item.capture,
                        "kind": item.kind,
                        "text": item.text.chars().take(300).collect::<String>(),
                    }));
                }
            }
            Err(message) => errors.push(format!("{}: {message}", path.display())),
        }
        if truncated {
            break;
        }
    }
    Ok(json!({
        "query": query_text,
        "files_scanned": files_scanned,
        "count": matches.len(),
        "matches": matches,
        "errors": errors,
        "truncated": truncated,
    }))
}

pub fn replace_capture(
    path: &Path,
    query_text: &str,
    capture: &str,
    replacement: &str,
    write: bool,
) -> Result<Value, String> {
    let source =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let language = AstLanguage::from_path(path)
        .ok_or_else(|| format!("unsupported language for {}", path.display()))?;
    let tree = parse(&source, language, path)?;
    let grammar = language.grammar(path);
    let query =
        Query::new(&grammar, query_text).map_err(|err| format!("invalid query: {err:?}"))?;
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
    let mut edits: Vec<(usize, usize, String, usize, usize, String, String)> = Vec::new();
    while let Some(item) = matches.next() {
        let mut named: Vec<(String, String)> = Vec::new();
        for capture_ref in item.captures {
            let name = names
                .get(capture_ref.index as usize)
                .map(|value| (*value).to_string())
                .unwrap_or_default();
            let text = capture_ref
                .node
                .utf8_text(source.as_bytes())
                .unwrap_or_default()
                .to_string();
            named.push((name, text));
        }
        for capture_ref in item.captures {
            let name = names
                .get(capture_ref.index as usize)
                .map(|value| (*value).to_string())
                .unwrap_or_default();
            if name != capture {
                continue;
            }
            let rendered = render_template(replacement, &named);
            let node = capture_ref.node;
            let old = node
                .utf8_text(source.as_bytes())
                .unwrap_or_default()
                .to_string();
            let position = node.start_position();
            edits.push((
                node.start_byte(),
                node.end_byte(),
                rendered,
                position.row + 1,
                position.column + 1,
                old,
                name,
            ));
        }
    }
    edits.sort_by(|left, right| right.0.cmp(&left.0));
    ensure_disjoint_edits(
        edits.iter().map(|edit| (edit.0, edit.1)).collect(),
        source.len(),
    )?;
    let mut updated = source.clone();
    for (start, end, rendered, _, _, _, _) in &edits {
        updated.replace_range(*start..*end, rendered);
    }
    if write && !edits.is_empty() {
        fs::write(path, updated)
            .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    }
    let changes: Vec<Value> = edits
        .iter()
        .map(|(_, _, rendered, line, column, old, _)| {
            json!({
                "line": line,
                "column": column,
                "old": old,
                "new": rendered,
            })
        })
        .collect();
    Ok(json!({
        "path": path.to_string_lossy(),
        "capture": capture,
        "applied": edits.len(),
        "written": write && !edits.is_empty(),
        "changes": changes,
    }))
}

fn ensure_disjoint_edits(mut ranges: Vec<(usize, usize)>, source_len: usize) -> Result<(), String> {
    ranges.sort();
    let mut previous_end = 0usize;
    for (start, end) in ranges {
        if start > end || end > source_len {
            return Err(format!(
                "edit range {start}..{end} is outside the {source_len}-byte source"
            ));
        }
        if start < previous_end {
            return Err(format!(
                "captured ranges overlap ({previous_end} > {start}); narrow the query so no two captures share bytes"
            ));
        }
        previous_end = end;
    }
    Ok(())
}

fn render_template(template: &str, captures: &[(String, String)]) -> String {
    let mut rendered = template.to_string();
    for (name, text) in captures {
        rendered = rendered.replace(&format!("{{{name}}}"), text);
    }
    rendered
}

pub fn rename_identifier(path: &Path, from: &str, to: &str, write: bool) -> Result<Value, String> {
    let language = AstLanguage::from_path(path)
        .ok_or_else(|| format!("unsupported language for {}", path.display()))?;
    let query_text = language.identifier_query();
    let source =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let tree = parse(&source, language, path)?;
    let grammar = language.grammar(path);
    let query =
        Query::new(&grammar, query_text).map_err(|err| format!("invalid query: {err:?}"))?;
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
    let mut edits: Vec<(usize, usize, usize, usize)> = Vec::new();
    while let Some(item) = matches.next() {
        for capture in item.captures {
            let name = names
                .get(capture.index as usize)
                .map(|value| (*value).to_string())
                .unwrap_or_default();
            if name != "id" {
                continue;
            }
            let node = capture.node;
            let text = node.utf8_text(source.as_bytes()).unwrap_or_default();
            if text == from {
                let position = node.start_position();
                edits.push((
                    node.start_byte(),
                    node.end_byte(),
                    position.row + 1,
                    position.column + 1,
                ));
            }
        }
    }
    edits.sort_by(|left, right| right.0.cmp(&left.0));
    ensure_disjoint_edits(
        edits.iter().map(|edit| (edit.0, edit.1)).collect(),
        source.len(),
    )?;
    let mut updated = source.clone();
    for (start, end, _, _) in &edits {
        updated.replace_range(*start..*end, to);
    }
    if write && !edits.is_empty() {
        fs::write(path, updated)
            .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    }
    let changes: Vec<Value> = edits
        .iter()
        .map(|(_, _, line, column)| json!({"line": line, "column": column, "from": from, "to": to}))
        .collect();
    Ok(json!({
        "path": path.to_string_lossy(),
        "renamed": edits.len(),
        "written": write && !edits.is_empty(),
        "changes": changes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tipple-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_rust_function_names_with_query() {
        let dir = temp_dir("ast-search");
        let file = dir.join("lib.rs");
        fs::write(&file, "fn hello() {}\nfn world() {}\n").unwrap();
        let result =
            structural_search(&dir, "(function_item name: (identifier) @name)", None, None)
                .unwrap();
        assert_eq!(result["count"], 2);
        assert_eq!(result["matches"][0]["capture"], "name");
        assert_eq!(result["matches"][0]["text"], "hello");
        assert_eq!(result["matches"][0]["line"], 1);
        assert_eq!(result["matches"][1]["text"], "world");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replaces_captured_nodes_in_typescript() {
        let dir = temp_dir("ast-replace");
        let file = dir.join("app.ts");
        fs::write(&file, "function oldName() {\n  return 1;\n}\n").unwrap();
        let query = "(function_declaration name: (identifier) @fn)";
        let result = replace_capture(&file, query, "fn", "renamedFn", true).unwrap();
        assert_eq!(result["applied"], 1);
        assert_eq!(result["written"], true);
        let updated = fs::read_to_string(&file).unwrap();
        assert!(updated.contains("function renamedFn()"));
        assert!(!updated.contains("oldName"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn renames_identifiers_in_python() {
        let dir = temp_dir("ast-rename");
        let file = dir.join("main.py");
        fs::write(&file, "old_name = 1\nprint(old_name)\nold_name_extra = 2\n").unwrap();
        let result = rename_identifier(&file, "old_name", "new_name", true).unwrap();
        assert_eq!(result["renamed"], 2);
        let updated = fs::read_to_string(&file).unwrap();
        assert!(updated.contains("new_name = 1"));
        assert!(updated.contains("print(new_name)"));
        assert!(updated.contains("old_name_extra = 2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn go_struct_query_and_unsupported_files() {
        let dir = temp_dir("ast-go");
        let file = dir.join("main.go");
        fs::write(
            &file,
            "package main\n\ntype Server struct{}\n\ntype Client struct{}\n",
        )
        .unwrap();
        let result = structural_search(
            &dir,
            "(type_declaration (type_spec name: (type_identifier) @type))",
            None,
            None,
        )
        .unwrap();
        assert_eq!(result["count"], 2);
        let notes = dir.join("notes.txt");
        fs::write(&notes, "hello").unwrap();
        let result = structural_search(&dir, "(identifier) @id", Some(&notes), None).unwrap_err();
        assert!(result.contains("unsupported language"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_disjoint_edits_accepts_adjacent_and_rejects_overlap() {
        assert!(ensure_disjoint_edits(vec![(0, 3), (3, 6)], 10).is_ok());
        let overlap = ensure_disjoint_edits(vec![(0, 5), (3, 6)], 10).unwrap_err();
        assert!(overlap.contains("overlap"), "{overlap}");
        let outside = ensure_disjoint_edits(vec![(4, 12)], 10).unwrap_err();
        assert!(outside.contains("outside"), "{outside}");
    }

    #[test]
    fn overlapping_replace_capture_edits_leave_the_file_untouched() {
        let dir = temp_dir("ast-overlap");
        let file = dir.join("lib.rs");
        let original = "fn hello() {}
";
        fs::write(&file, original).unwrap();
        let query = "((function_item (identifier) @target) @target)";
        let error = replace_capture(&file, query, "target", "x", true).unwrap_err();
        assert!(error.contains("overlap"), "{error}");
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
        let _ = fs::remove_dir_all(&dir);
    }
}
