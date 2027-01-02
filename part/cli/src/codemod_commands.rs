use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use serde_json::{json, Value};
use tipple_tools::ast::{self, AstLanguage};

use crate::Output;

#[derive(Args, Debug)]
pub struct CodemodArgs {
    #[command(subcommand)]
    pub action: Option<CodemodAction>,
}

#[derive(Subcommand, Debug)]
pub enum CodemodAction {
    #[command(about = "List the built-in migration recipes")]
    List {
        #[arg(long, help = "Print recipes as JSON")]
        json: bool,
    },
    #[command(about = "Run a migration recipe, printing a diff unless --apply is passed")]
    Run(CodemodRunArgs),
}

#[derive(Args, Debug)]
pub struct CodemodRunArgs {
    #[arg(help = "Recipe id to run")]
    pub recipe: String,
    #[arg(long, default_value = ".", help = "Directory to rewrite")]
    pub dir: PathBuf,
    #[arg(long, help = "Only consider files matching this glob")]
    pub glob: Option<String>,
    #[arg(
        long = "arg",
        value_name = "KEY=VALUE",
        help = "Recipe argument such as from=old_name or to=new_name"
    )]
    pub args: Vec<String>,
    #[arg(
        long,
        help = "Write the rewritten files instead of only showing a diff"
    )]
    pub apply: bool,
    #[arg(long, help = "Print the result as JSON")]
    pub json: bool,
}

struct Recipe {
    id: &'static str,
    description: &'static str,
    args: &'static [&'static str],
    query: fn(&str) -> Option<&'static str>,
}

const RECIPES: &[Recipe] = &[
    Recipe {
        id: "rename-identifier",
        description: "Rename an identifier or API symbol in every supported source file",
        args: &["from", "to"],
        query: |language| {
            match language {
            "go" => Some("[(identifier) (field_identifier) (type_identifier)] @target"),
            "typescript" => Some(
                "[(identifier) (property_identifier) (shorthand_property_identifier) (shorthand_property_identifier_pattern) (type_identifier)] @target",
            ),
            "python" => Some("(identifier) @target"),
            "rust" => Some("[(identifier) (type_identifier) (field_identifier)] @target"),
            _ => None,
        }
        },
    },
    Recipe {
        id: "rename-macro",
        description:
            "Rename a Rust macro invocation, for example a placeholder macro to a custom one",
        args: &["from", "to"],
        query: |language| {
            (language == "rust").then_some(
                "(macro_invocation macro: [(identifier) @target (scoped_identifier name: (identifier) @target)])\n(token_tree (identifier) @target . \"!\")",
            )
        },
    },
    Recipe {
        id: "rename-method",
        description: "Rename a method call on any receiver across Rust, Python, TypeScript, and Go",
        args: &["from", "to"],
        query: |language| {
            match language {
            "rust" => Some("(call_expression function: [(field_expression field: (field_identifier) @target) (generic_function function: (field_expression field: (field_identifier) @target))])"),
            "python" => Some("(call function: (attribute attribute: (identifier) @target))\n(function_definition name: (identifier) @target)"),
            "typescript" => Some(
                "(call_expression function: (member_expression property: (property_identifier) @target))\n(method_definition name: (property_identifier) @target)\n(method_signature name: (property_identifier) @target)\n(abstract_method_signature name: (property_identifier) @target)",
            ),
            "go" => Some(
                "(call_expression function: (selector_expression field: (field_identifier) @target))",
            ),
            _ => None,
        }
        },
    },
];

fn find_recipe(id: &str) -> Option<&'static Recipe> {
    RECIPES.iter().find(|recipe| recipe.id == id)
}

fn parse_args(raw: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut parsed = BTreeMap::new();
    for item in raw {
        let (key, value) = item
            .split_once('=')
            .ok_or_else(|| format!("argument `{item}` must be key=value"))?;
        parsed.insert(key.trim().to_string(), value.to_string());
    }
    Ok(parsed)
}

#[derive(Debug)]
struct Edit {
    start: usize,
    end: usize,
    line: usize,
    column: usize,
    old: String,
    new: String,
}

fn render_replacement(template: &str, matched: &str) -> Result<String, String> {
    if template.is_empty() {
        return Err("replacement text must not be empty".to_string());
    }
    let mut rendered = template.to_string();
    let mut rest = rendered.as_str();
    while let Some(open) = rest.find('{') {
        let tail = &rest[open + 1..];
        let Some(close) = tail.find('}') else {
            break;
        };
        let name = &tail[..close];
        if name != "match" {
            return Err(format!("unknown placeholder {{{name}}} in replacement"));
        }
        rest = &tail[close + 1..];
    }
    rendered = rendered.replace("{match}", matched);
    Ok(rendered)
}

fn edits_for_file(
    recipe: &Recipe,
    path: &Path,
    from: &str,
    to: &str,
) -> Result<(String, Vec<Edit>), String> {
    let source = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let Some(language) = AstLanguage::from_path(path) else {
        return Ok((source, Vec::new()));
    };
    let Some(query) = (recipe.query)(language.id()) else {
        return Ok((source, Vec::new()));
    };
    let matches = ast::query_matches(&source, path, query)
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let mut edits: Vec<Edit> = Vec::new();
    for item in matches {
        if item.capture != "target" || item.text != from {
            continue;
        }
        let rendered = render_replacement(to, &item.text)?;
        edits.push(Edit {
            start: item.start_byte,
            end: item.end_byte,
            line: item.line,
            column: item.column,
            old: item.text,
            new: rendered,
        });
    }
    edits.sort_by_key(|edit| edit.start);
    for pair in edits.windows(2) {
        if pair[0].end > pair[1].start || pair[0].start == pair[1].start {
            return Err(format!(
                "ambiguous match in {} at line {}: overlapping targets cannot be rewritten safely",
                path.display(),
                pair[1].line
            ));
        }
    }
    Ok((source, edits))
}

fn apply_edits(source: &str, edits: &[Edit]) -> String {
    let mut updated = source.to_string();
    for edit in edits.iter().rev() {
        if edit.start > updated.len() || edit.end > updated.len() || edit.start > edit.end {
            continue;
        }
        updated.replace_range(edit.start..edit.end, &edit.new);
    }
    updated
}

fn unified_diff(path: &Path, old: &str, new: &str) -> String {
    if old == new {
        return String::new();
    }
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < old_lines.len().saturating_sub(prefix)
        && suffix < new_lines.len().saturating_sub(prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let mut out = String::new();
    out.push_str(&format!("--- a/{}\n", path.display()));
    out.push_str(&format!("+++ b/{}\n", path.display()));
    out.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        prefix + 1,
        old_lines.len().saturating_sub(prefix + suffix),
        prefix + 1,
        new_lines.len().saturating_sub(prefix + suffix)
    ));
    for line in &old_lines[prefix..old_lines.len().saturating_sub(suffix)] {
        out.push_str(&format!("-{line}\n"));
    }
    for line in &new_lines[prefix..new_lines.len().saturating_sub(suffix)] {
        out.push_str(&format!("+{line}\n"));
    }
    out
}

pub fn codemod_command(args: CodemodArgs) -> Output {
    match args.action {
        None | Some(CodemodAction::List { json: false }) => list_recipes(),
        Some(CodemodAction::List { json: true }) => {
            let recipes: Vec<Value> = RECIPES
                .iter()
                .map(|recipe| {
                    json!({
                        "id": recipe.id,
                        "description": recipe.description,
                        "args": recipe.args,
                    })
                })
                .collect();
            Output::ok(format!(
                "{}\n",
                serde_json::to_string_pretty(&recipes).unwrap_or_else(|_| "[]".to_string())
            ))
        }
        Some(CodemodAction::Run(args)) => run_recipe(args),
    }
}

fn list_recipes() -> Output {
    let mut out = String::new();
    for recipe in RECIPES {
        out.push_str(&format!("{:<20} {}\n", recipe.id, recipe.description));
    }
    Output::ok(out)
}

struct FileResult {
    path: PathBuf,
    source: String,
    updated: String,
    edits: Vec<Edit>,
}

fn run_recipe(args: CodemodRunArgs) -> Output {
    let Some(recipe) = find_recipe(&args.recipe) else {
        return Output::error(format!(
            "tipple: codemod: unknown recipe `{}`; run `tipple codemod list`",
            args.recipe
        ));
    };
    let values = match parse_args(&args.args) {
        Ok(values) => values,
        Err(err) => return Output::error(format!("tipple: codemod: {err}")),
    };
    for required in recipe.args {
        if values
            .get(*required)
            .map(|v| v.trim().is_empty())
            .unwrap_or(true)
        {
            return Output::error(format!(
                "tipple: codemod: recipe `{}` requires --arg {required}=<value>",
                recipe.id
            ));
        }
    }
    let from = values.get("from").cloned().unwrap_or_default();
    let to = values.get("to").cloned().unwrap_or_default();
    if let Err(err) = render_replacement(&to, &from) {
        return Output::error(format!("tipple: codemod: {err}"));
    }
    let root = if args.dir.is_absolute() {
        args.dir.clone()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(&args.dir)
    };
    let root = std::fs::canonicalize(&root).unwrap_or(root);
    if !root.is_dir() {
        return Output::error(format!(
            "tipple: codemod: not a directory: {}",
            root.display()
        ));
    }
    let files = match ast::target_files(&root, None, args.glob.as_deref()) {
        Ok(files) => files,
        Err(err) => return Output::error(format!("tipple: codemod: {err}")),
    };
    let mut results: Vec<FileResult> = Vec::new();
    for relative in files {
        let path = root.join(&relative);
        let display = path
            .strip_prefix(&root)
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| relative.clone());
        let (source, edits) = match edits_for_file(recipe, &path, &from, &to) {
            Ok(result) => result,
            Err(err) => return Output::error(format!("tipple: codemod: {err}")),
        };
        if edits.is_empty() {
            continue;
        }
        let updated = apply_edits(&source, &edits);
        results.push(FileResult {
            path: display,
            source,
            updated,
            edits,
        });
    }
    let total_matches: usize = results.iter().map(|result| result.edits.len()).sum();
    let changed_files = results.len();
    if args.apply {
        for result in &results {
            let target = root.join(&result.path);
            if let Err(err) = std::fs::write(&target, &result.updated) {
                return Output::error(format!(
                    "tipple: codemod: cannot write {}: {err}",
                    target.display()
                ));
            }
        }
    }
    if args.json {
        let changes: Vec<Value> = results
            .iter()
            .map(|result| {
                let edits: Vec<Value> = result
                    .edits
                    .iter()
                    .map(|edit| {
                        json!({
                            "line": edit.line,
                            "column": edit.column,
                            "old": edit.old,
                            "new": edit.new,
                        })
                    })
                    .collect();
                json!({
                    "path": result.path.to_string_lossy(),
                    "edits": edits,
                })
            })
            .collect();
        let value = json!({
            "recipe": recipe.id,
            "applied": args.apply,
            "files": changed_files,
            "matches": total_matches,
            "changes": changes,
        });
        return Output::ok(format!(
            "{}\n",
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
        ));
    }
    let mut out = String::new();
    if !args.apply {
        for result in &results {
            out.push_str(&unified_diff(&result.path, &result.source, &result.updated));
        }
    }
    let verb = if args.apply { "applied" } else { "would apply" };
    out.push_str(&format!(
        "{}: {} recipe `{}` {verb} {total_matches} change(s) in {changed_files} file(s)\n",
        if args.apply { "codemod" } else { "dry-run" },
        if args.apply { "" } else { "." },
        recipe.id
    ));
    if !args.apply {
        out.push_str("rerun with --apply to write these changes\n");
    }
    Output::ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_targets_fail_as_ambiguous() {
        let root = std::env::temp_dir().join(format!(
            "tipple-codemod-ambiguous-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("nested.rs");
        std::fs::write(&path, "fn main() { let x = foo(); }\n").unwrap();
        let recipe = Recipe {
            id: "wrap-call",
            description: "test recipe",
            args: &["from", "to"],
            query: |language| {
                (language == "rust")
                    .then_some("(call_expression) @target\n(call_expression) @target")
            },
        };
        let err = edits_for_file(&recipe, &path, "foo()", "Ok({match})").unwrap_err();
        assert!(err.contains("ambiguous match"), "unexpected error: {err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_placeholder_is_rejected() {
        let err = render_replacement("Ok({other})", "value").unwrap_err();
        assert!(err.contains("unknown placeholder"), "unexpected: {err}");
    }
}
