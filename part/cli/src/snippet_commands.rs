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
            output.stderr.push_str(&warning_text);
            output
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippet(name: &str, description: &str, prompt: &str, source: &str) -> Snippet {
        Snippet {
            name: name.to_string(),
            description: description.to_string(),
            prompt: prompt.to_string(),
            source: PathBuf::from(source),
        }
    }

    #[test]
    fn list_shows_description_fallback_and_source() {
        let report = SnippetLoadReport {
            snippets: vec![
                snippet("empty", "   ", "do things", "/tmp/snippets/empty.md"),
                snippet("built", "", "be helpful", "builtin"),
                snippet(
                    "trimmed",
                    "  Sums numbers  ",
                    "add",
                    "/tmp/snippets/trimmed.md",
                ),
            ],
            warnings: Vec::new(),
        };
        let text = format_snippet_list(&report);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "empty\t(no description)\t/tmp/snippets/empty.md");
        assert_eq!(lines[1], "built\t(no description)\tbuiltin");
        assert_eq!(lines[2], "trimmed\tSums numbers\t/tmp/snippets/trimmed.md");
    }

    #[test]
    fn list_is_empty_for_no_snippets() {
        let report = SnippetLoadReport::default();
        assert_eq!(format_snippet_list(&report), "");
    }

    #[test]
    fn show_renders_metadata_and_indented_prompt() {
        let item = snippet(
            "review",
            "  Review a diff  ",
            "read the diff\nexplain it",
            "/tmp/snippets/review.md",
        );
        let text = format_snippet_show(&item);
        assert_eq!(
            text,
            "name: review\ndescription: Review a diff\nsource: /tmp/snippets/review.md\nprompt:\n  read the diff\n  explain it\n"
        );
    }

    #[test]
    fn show_falls_back_for_missing_description_and_marks_builtin() {
        let item = snippet("builtin-one", "", "do it", "builtin");
        let text = format_snippet_show(&item);
        assert!(text.contains("description: (none)\n"));
        assert!(text.contains("source: builtin\n"));
        assert!(text.ends_with("prompt:\n  do it\n"));
    }
}
