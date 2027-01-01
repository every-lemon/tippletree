use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use tipple_config::{
    load_tool_files, parse_tool_file, render_tool_file, validate_tool_name, Paths,
};

use crate::{Output, ToolsAction, ToolsArgs};

pub fn tools_command(args: ToolsArgs) -> Output {
    let paths = tipple_config::paths();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match args.action.unwrap_or(ToolsAction::List { json: false }) {
        ToolsAction::List { json } => list(&paths, &cwd, json),
        ToolsAction::Validate { path } => validate(&paths, &cwd, path),
        ToolsAction::New { name, dir } => scaffold(&cwd, &name, dir),
    }
}

fn list(paths: &Paths, cwd: &Path, as_json: bool) -> Output {
    let config = tipple_config::load_from(&paths.config_file).unwrap_or_default();
    let (files, warnings) = load_tool_files(&paths.config_dir, cwd);
    let mut rows: Vec<(String, String, String)> = Vec::new();
    let mut seen = Vec::new();
    for file in &files {
        rows.push((
            file.name.clone(),
            file.path.display().to_string(),
            file.definition.description.trim().to_string(),
        ));
        seen.push(file.name.clone());
    }
    for (name, definition) in &config.tools.custom {
        if seen.contains(name) {
            continue;
        }
        rows.push((
            name.clone(),
            "config.toml".to_string(),
            definition.description.trim().to_string(),
        ));
    }
    rows.sort();
    if as_json {
        let payload = json!({
            "tools": rows
                .iter()
                .map(|(name, source, description)| json!({
                    "name": name,
                    "source": source,
                    "description": description,
                }))
                .collect::<Vec<_>>(),
            "warnings": warnings,
        });
        return Output::ok(format!("{payload}\n"));
    }
    let mut text = String::new();
    if rows.is_empty() {
        text.push_str("no custom tools defined (add .tippletree/tools/<name>.toml or [tools.custom.<name>])\n");
    }
    for (name, source, description) in &rows {
        text.push_str(&format!("{name}\t{source}\t{description}\n"));
    }
    for warning in &warnings {
        text.push_str(&format!("warning: {warning}\n"));
    }
    Output::ok(text)
}

fn validate(paths: &Paths, cwd: &Path, path: Option<PathBuf>) -> Output {
    let mut errors = Vec::new();
    let mut valid = 0;
    match path {
        Some(path) => match parse_tool_file(&path) {
            Ok(file) => valid += 1,
            Err(message) => errors.push(format!("{}: {message}", path.display())),
        },
        None => {
            let (files, warnings) = load_tool_files(&paths.config_dir, cwd);
            valid = files.len();
            errors.extend(warnings);
        }
    }
    if errors.is_empty() {
        return Output::ok(format!("{valid} custom tool files valid\n"));
    }
    let mut text = String::new();
    for error in &errors {
        text.push_str(&format!("{error}\n"));
    }
    Output::error(format!("tipple tools: {}", text.trim_end()))
}

fn scaffold(cwd: &Path, name: &str, dir: Option<PathBuf>) -> Output {
    if let Err(message) = validate_tool_name(name.trim()) {
        return Output::error(format!("tipple tools: {message}"));
    }
    let name = name.trim();
    let dir = dir.unwrap_or_else(|| cwd.join(".tippletree").join("tools"));
    if let Err(err) = fs::create_dir_all(&dir) {
        return Output::error(format!("tipple tools: {}: {err}", dir.display()));
    }
    let path = dir.join(format!("{name}.toml"));
    if path.exists() {
        return Output::error(format!("tipple tools: {} already exists", path.display()));
    }
    match fs::write(&path, render_tool_file(name)) {
        Ok(()) => Output::ok(format!("wrote {}\n", path.display())),
        Err(err) => Output::error(format!("tipple tools: {}: {err}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "tipple-tools-cli-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn scaffold_writes_a_template_that_validates() {
        let root = temp_dir("scaffold");
        let output = scaffold(&root, "hello", None);
        assert_eq!(output.code, 0, "{}", output.stderr);
        let path = root.join(".tippletree").join("tools").join("hello.toml");
        assert!(path.is_file());
        let file = parse_tool_file(&path).unwrap();
        assert_eq!(file.name, "hello");
        assert!(scaffold(&root, "hello", None).code != 0);
    }

    #[test]
    fn scaffold_rejects_bad_names() {
        let root = temp_dir("bad-name");
        assert_ne!(scaffold(&root, "bad name", None).code, 0);
    }
}
