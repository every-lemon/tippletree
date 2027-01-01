use std::path::PathBuf;

use tipple_config::{Snippet, SnippetLoadReport, SnippetLoader};

use crate::{Output, SnippetAction, SnippetsArgs};

pub fn format_snippet_list(report: &SnippetLoadReport) -> String {
    let mut out = String::new();
    for snippet in &report.snippets {
        let source = if snippet.is_builtin() {
            "builtin".to_string()
        } else {
            snippet.source.display().to_string()
        };
        out.push_str(&format!(
            "{}\t{}\t{}\n",
            snippet.name,
            if snippet.description.trim().is_empty() {
                "(no description)"
            } else {
                snippet.description.trim()
            },
            source
        ));
    }
    out
}

pub fn format_snippet_show(snippet: &Snippet) -> String {
    let mut out = String::new();
    out.push_str(&format!("name: {}\n", snippet.name));
    out.push_str(&format!(
        "description: {}\n",
        if snippet.description.trim().is_empty() {
            "(none)"
        } else {
            snippet.description.trim()
        }
    ));
    out.push_str(&format!(
        "source: {}\n",
        if snippet.is_builtin() {
            "builtin".to_string()
        } else {
            snippet.source.display().to_string()
        }
    ));
    out.push_str("prompt:\n");
    for line in snippet.prompt.lines() {
        out.push_str(&format!("  {line}\n"));
    }
    out
}

pub fn snippet_command(args: SnippetsArgs) -> Output {
    let action = args.action.unwrap_or(SnippetAction::List);
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let report = SnippetLoader::from_env(&cwd).load();
    let warning_text = if report.warnings.is_empty() {
        String::new()
    } else {
        format!("{}\n", report.warnings.join("\n"))
    };
    match action {
        SnippetAction::List => {
            let mut output = Output::ok(format_snippet_list(&report));
            output.stderr = warning_text;
            output
        }
        SnippetAction::Show { name } => {
            let name = name.trim();
            if let Some(snippet) = report.get(name) {
                let mut output = Output::ok(format_snippet_show(snippet));
                output.stderr = warning_text;
                return output;
            }
            let mut output = Output::error(format!(
                "no snippet named `{name}` (available: {})",
                report.names().join(", ")
            ));
            output.stderr = warning_text;
            output
        }
    }
}
