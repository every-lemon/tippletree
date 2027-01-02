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

fn first_error_byte(node: tree_sitter::Node) -> Option<usize> {
    if node.is_error() || node.is_missing() {
        return Some(node.start_byte());
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.has_error() || child.is_missing() {
            if let Some(byte) = first_error_byte(child) {
                return Some(byte);
            }
        }
    }
    None
}

fn ensure_parses(tree: &tree_sitter::Tree, source: &str, path: &Path) -> Result<(), String> {
    let root = tree.root_node();
    if !root.has_error() {
        return Ok(());
    }
    let byte = first_error_byte(root).unwrap_or(root.start_byte());
    let (line, column) = line_and_column(source, byte);
    Err(format!(
        "cannot edit {}: parse error at line {line}, column {column}",
        path.display()
    ))
}

fn line_and_column(source: &str, byte: usize) -> (usize, usize) {
    let byte = byte.min(source.len());
    let before = &source[..byte];
    let line = before.bytes().filter(|value| *value == b'\n').count() + 1;
    let line_start = before.rfind('\n').map(|index| index + 1).unwrap_or(0);
    let column = source[line_start..byte].chars().count() + 1;
    (line, column)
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
            let (line, column) = line_and_column(source, node.start_byte());
            results.push(AstMatch {
                capture: names
                    .get(capture.index as usize)
                    .map(|name| (*name).to_string())
                    .unwrap_or_default(),
                kind: node.kind().to_string(),
                text,
                line,
                column,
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
            walk_files(root, &path, collected);
        } else if file_type.is_file() {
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
    if write {
        ensure_parses(&tree, &source, path)?;
    }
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
            let (line, column) = line_and_column(&source, node.start_byte());
            edits.push((
                node.start_byte(),
                node.end_byte(),
                rendered,
                line,
                column,
                old,
                name,
            ));
        }
    }
    ensure_disjoint(edits.iter().map(|edit| (edit.0, edit.1)), "captures")?;
    edits.sort_by(|left, right| right.0.cmp(&left.0));
    let mut updated = source.clone();
    for (start, end, rendered, _, _, _, _) in &edits {
        updated.replace_range(*start..*end, rendered);
    }
    if write && !edits.is_empty() {
        tipple_sandbox::write_file_no_follow(path, updated.as_bytes())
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

fn ensure_disjoint(
    ranges: impl Iterator<Item = (usize, usize)>,
    label: &str,
) -> Result<(), String> {
    let mut sorted: Vec<(usize, usize)> = ranges.collect();
    sorted.sort();
    for pair in sorted.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err(format!(
                "overlapping {label}: byte ranges {}..{} and {}..{} cannot be edited together; narrow the query",
                pair[0].0, pair[0].1, pair[1].0, pair[1].1
            ));
        }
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

pub fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_alphanumeric() || ch == '_')
}

pub fn rename_identifier(path: &Path, from: &str, to: &str, write: bool) -> Result<Value, String> {
    if from.trim().is_empty() {
        return Err("rename needs a non-empty identifier to replace".to_string());
    }
    if to.trim().is_empty() {
        return Err("rename needs a non-empty replacement identifier".to_string());
    }
    if !valid_identifier(from.trim()) {
        return Err(format!("`{from}` is not a valid identifier"));
    }
    if !valid_identifier(to.trim()) {
        return Err(format!("`{to}` is not a valid identifier"));
    }
    let language = AstLanguage::from_path(path)
        .ok_or_else(|| format!("unsupported language for {}", path.display()))?;
    let query_text = language.identifier_query();
    let source =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let tree = parse(&source, language, path)?;
    if write {
        ensure_parses(&tree, &source, path)?;
    }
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
                let (line, column) = line_and_column(&source, node.start_byte());
                edits.push((node.start_byte(), node.end_byte(), line, column));
            }
        }
    }
    ensure_disjoint(edits.iter().map(|edit| (edit.0, edit.1)), "identifiers")?;
    edits.sort_by(|left, right| right.0.cmp(&left.0));
    let mut updated = source.clone();
    for (start, end, _, _) in &edits {
        updated.replace_range(*start..*end, to);
    }
    if write && !edits.is_empty() {
        tipple_sandbox::write_file_no_follow(path, updated.as_bytes())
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
    fn overlapping_captures_are_rejected_instead_of_silently_mangled() {
        let dir = temp_dir("overlap");
        let file = dir.join("lib.rs");
        fs::write(&file, "fn alpha() {}\n").unwrap();
        let query = "(function_item) @target (function_item name: (identifier) @target)";
        let error =
            replace_capture(&file, query, "target", "yyyyyyyyyyyyyyyyyyyy", false).unwrap_err();
        assert!(error.contains("overlapping captures"), "{error}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "fn alpha() {}\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_rejects_blank_identifiers_without_touching_the_file() {
        let dir = temp_dir("blank-rename");
        let file = dir.join("demo.rs");
        fs::write(&file, "fn alpha() -> i32 { 1 }\n").unwrap();
        let empty_to = rename_identifier(&file, "alpha", "   ", true).unwrap_err();
        assert!(empty_to.contains("non-empty replacement"), "{empty_to}");
        let empty_from = rename_identifier(&file, "", "beta", true).unwrap_err();
        assert!(empty_from.contains("non-empty identifier"), "{empty_from}");
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "fn alpha() -> i32 { 1 }\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_rejects_names_that_are_not_identifiers() {
        let dir = temp_dir("identifier-shape");
        let file = dir.join("demo.rs");
        fs::write(&file, "fn alpha() -> i32 { 1 }\n").unwrap();
        let spaced = rename_identifier(&file, "alpha", "new name", true).unwrap_err();
        assert!(spaced.contains("not a valid identifier"), "{spaced}");
        let digit = rename_identifier(&file, "alpha", "2beta", true).unwrap_err();
        assert!(digit.contains("not a valid identifier"), "{digit}");
        let bad_from = rename_identifier(&file, "a-b", "beta", true).unwrap_err();
        assert!(bad_from.contains("not a valid identifier"), "{bad_from}");
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "fn alpha() -> i32 { 1 }\n"
        );
        let ok = rename_identifier(&file, "alpha", "beta_2", true).unwrap();
        assert_eq!(ok.get("renamed").and_then(Value::as_u64), Some(1));
        assert!(fs::read_to_string(&file).unwrap().contains("fn beta_2()"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn columns_count_characters_not_utf8_bytes() {
        let dir = temp_dir("columns");
        let file = dir.join("demo.rs");
        fs::write(&file, "const café = alpha;\nfn beta() {}\n").unwrap();
        let matches = query_matches(
            "const café = alpha;\nfn beta() {}\n",
            &file,
            "(identifier) @id",
        )
        .unwrap();
        let alpha = matches
            .iter()
            .find(|item| item.text == "alpha")
            .expect("alpha identifier");
        assert_eq!(alpha.line, 1);
        assert_eq!(alpha.column, 14);
        let beta = matches
            .iter()
            .find(|item| item.text == "beta")
            .expect("beta identifier");
        assert_eq!(beta.line, 2);
        assert_eq!(beta.column, 4);
        let renamed = rename_identifier(&file, "alpha", "gamma", false).unwrap();
        assert_eq!(renamed["changes"][0]["line"], 1);
        assert_eq!(renamed["changes"][0]["column"], 14);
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

    #[cfg(unix)]
    #[test]
    fn rename_refuses_to_write_through_a_symlink() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("ast-symlink-write");
        let outside = dir.join("outside.rs");
        fs::write(&outside, "fn alpha() {}\n").unwrap();
        let link = dir.join("link.rs");
        symlink(&outside, &link).unwrap();
        let result = rename_identifier(&link, "alpha", "beta", true);
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "fn alpha() {}\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_and_rename_refuse_a_source_that_does_not_parse() {
        let dir = temp_dir("ast-broken");
        let file = dir.join("broken.rs");
        let broken = "fn alpha() {\n    let value = 1;\n";
        fs::write(&file, broken).unwrap();

        let replaced = replace_capture(
            &file,
            "(function_item name: (identifier) @name)",
            "name",
            "beta",
            true,
        )
        .unwrap_err();
        assert!(replaced.contains("cannot edit"), "{replaced}");
        assert!(replaced.contains("broken.rs"), "{replaced}");
        assert!(replaced.contains("parse error at line"), "{replaced}");

        let renamed = rename_identifier(&file, "alpha", "beta", true).unwrap_err();
        assert!(renamed.contains("cannot edit"), "{renamed}");
        assert!(renamed.contains("broken.rs"), "{renamed}");
        assert!(renamed.contains("parse error at line"), "{renamed}");
        assert_eq!(fs::read_to_string(&file).unwrap(), broken);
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
    fn walker_skips_symlinks_out_of_the_workspace() {
        let base = temp_dir("ast-walk-symlink");
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("lib.rs");
        fs::write(&outside_file, "fn old_name() {}\n").unwrap();
        fs::write(workspace.join("main.rs"), "fn old_name() {}\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, workspace.join("link")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside_file, workspace.join("alias.rs")).unwrap();
        let targets = target_files(&workspace, None, None).unwrap();
        assert_eq!(targets, vec![workspace.join("main.rs")]);
        let found = structural_search(&workspace, "(identifier) @id", None, None).unwrap();
        assert!(
            found["matches"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["file"].as_str().unwrap_or("") == "main.rs"),
            "{found}"
        );
        for target in &targets {
            rename_identifier(target, "old_name", "new_name", true).unwrap();
        }
        assert_eq!(
            fs::read_to_string(&outside_file).unwrap(),
            "fn old_name() {}\n"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("main.rs")).unwrap(),
            "fn new_name() {}\n"
        );
        let _ = fs::remove_dir_all(&base);
    }
}
