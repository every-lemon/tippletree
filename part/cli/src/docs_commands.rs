use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use clap::{Command as ClapCommand, CommandFactory};

use crate::{Cli, DocsAction, DocsArgs, Output};

pub const REFERENCE_CLI: &str = "reference/cli.md";
pub const REFERENCE_TOOLS: &str = "reference/tools.md";
pub const REFERENCE_SLASH: &str = "reference/slash-commands.md";

pub struct GeneratedDoc {
    pub path: &'static str,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriftFinding {
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct DriftReport {
    pub findings: Vec<DriftFinding>,
    pub reference_docs: usize,
    pub markdown_files: usize,
}

impl DriftReport {
    pub fn clean(&self) -> bool {
        self.findings.is_empty()
    }
}

fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn escape_cell(text: &str) -> String {
    clean(text).replace('|', "\\|")
}

fn arg_label(arg: &clap::Arg) -> String {
    if arg.is_positional() {
        let name = arg
            .get_value_names()
            .and_then(|names| names.first())
            .map(|name| name.to_string())
            .unwrap_or_else(|| arg.get_id().to_string());
        return format!("`<{name}>`");
    }
    let mut parts = Vec::new();
    if let Some(short) = arg.get_short() {
        parts.push(format!("-{short}"));
    }
    if let Some(long) = arg.get_long() {
        parts.push(format!("--{long}"));
    }
    let mut label = parts.join(", ");
    if arg.get_action().takes_values() {
        let names: Vec<String> = arg
            .get_value_names()
            .map(|names| names.iter().map(|name| name.to_string()).collect())
            .unwrap_or_default();
        if !names.is_empty() {
            let rendered: Vec<String> = names.iter().map(|name| format!("<{name}>")).collect();
            label.push(' ');
            label.push_str(&rendered.join(" "));
        }
    }
    format!("`{label}`")
}

fn render_args_table<'a>(
    out: &mut String,
    args: impl IntoIterator<Item = &'a clap::Arg>,
    include_globals: bool,
) {
    let rows: Vec<&clap::Arg> = args
        .into_iter()
        .filter(|arg| include_globals || !arg.is_global_set())
        .filter(|arg| !matches!(arg.get_id().as_str(), "help" | "version"))
        .collect();
    if rows.is_empty() {
        return;
    }
    out.push_str("| Flag | Description | Default |\n| --- | --- | --- |\n");
    for arg in rows {
        let mut description = arg
            .get_help()
            .map(|help| help.to_string())
            .unwrap_or_default();
        let possible: Vec<String> = arg
            .get_possible_values()
            .into_iter()
            .map(|value| value.get_name().to_string())
            .filter(|name| name != "true" && name != "false")
            .map(|name| format!("`{name}`"))
            .collect();
        if !possible.is_empty() {
            if !description.is_empty() {
                description.push(' ');
            }
            let _ = write!(description, "One of {}.", possible.join(", "));
        }
        let default = arg
            .get_default_values()
            .iter()
            .map(|value| value.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let default_cell = if default.is_empty() {
            String::new()
        } else {
            format!("`{}`", escape_cell(&default))
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} |",
            arg_label(arg),
            escape_cell(&description),
            default_cell
        );
    }
    out.push('\n');
}

fn render_command(out: &mut String, command: &ClapCommand, path: &[String], depth: usize) {
    let hashes = "#".repeat((depth + 2).min(6));
    let prefix = format!("tipple {}", path.join(" "));
    let _ = writeln!(out, "{hashes} `{prefix}`");
    if let Some(about) = command.get_about() {
        let about = clean(&about.to_string());
        if !about.is_empty() {
            let _ = write!(out, "\n{about}\n");
        }
    }
    out.push('\n');
    render_args_table(out, command.get_arguments(), false);
    for sub in command.get_subcommands() {
        if sub.get_name() == "help" {
            continue;
        }
        let mut child = path.to_vec();
        child.push(sub.get_name().to_string());
        render_command(out, sub, &child, depth + 1);
    }
}

pub fn render_cli_reference() -> String {
    let mut out = String::new();
    out.push_str("# Generated CLI reference\n\n");
    out.push_str(
        "Generated from the `tipple` command tree by `tipple docs generate`. Do not edit this\n\
         file by hand; rerun `tipple docs generate` after adding or changing a command or flag.\n\n",
    );
    out.push_str("## Global options\n\n");
    let root = Cli::command();
    render_args_table(&mut out, root.get_arguments(), true);
    for sub in root.get_subcommands() {
        if sub.get_name() == "help" {
            continue;
        }
        render_command(&mut out, sub, &[sub.get_name().to_string()], 0);
    }
    out
}

fn permission_label(permission: Option<tipple_config::Permission>) -> &'static str {
    match permission {
        Some(tipple_config::Permission::Allow) => "allow",
        Some(tipple_config::Permission::Ask) => "ask",
        Some(tipple_config::Permission::Deny) => "deny",
        None => "from config",
    }
}

pub fn render_tool_reference() -> String {
    let mut out = String::new();
    out.push_str("# Generated tool reference\n\n");
    out.push_str(
        "Generated from the built-in tool registry by `tipple docs generate`. Do not edit this\n\
         file by hand; rerun `tipple docs generate` after adding or changing a tool.\n\n",
    );
    out.push_str("| Tool | Permission | Description |\n| --- | --- | --- |\n");
    let mut tools = tipple_tools::all_builtin_tools();
    tools.sort_by_key(|tool| tool.name().to_string());
    for tool in tools {
        let _ = writeln!(
            out,
            "| `{}` | {} | {} |",
            tool.name(),
            permission_label(tool.default_permission()),
            escape_cell(tool.description())
        );
    }
    out
}

pub fn render_slash_reference() -> String {
    let mut out = String::new();
    out.push_str("# Generated slash command reference\n\n");
    out.push_str(
        "Generated from the TUI command table by `tipple docs generate`. Do not edit this\n\
         file by hand; rerun `tipple docs generate` after adding or changing a slash command.\n\n",
    );
    out.push_str("| Command | Description |\n| --- | --- |\n");
    for (name, description) in tipple_tui::state::COMMANDS {
        let _ = writeln!(out, "| `{name}` | {} |", escape_cell(description));
    }
    out
}

pub fn generated_docs() -> Vec<GeneratedDoc> {
    vec![
        GeneratedDoc {
            path: REFERENCE_CLI,
            content: render_cli_reference(),
        },
        GeneratedDoc {
            path: REFERENCE_TOOLS,
            content: render_tool_reference(),
        },
        GeneratedDoc {
            path: REFERENCE_SLASH,
            content: render_slash_reference(),
        },
    ]
}

pub fn generate_docs(dir: &Path, check: bool) -> Output {
    if check {
        return check_generated_docs(dir);
    }
    let mut out = String::new();
    let mut errors = String::new();
    for doc in generated_docs() {
        let target = dir.join(doc.path);
        if let Some(parent) = target.parent() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                let _ = writeln!(errors, "tipple docs: {}: {err}", target.display());
                continue;
            }
        }
        match std::fs::write(&target, &doc.content) {
            Ok(()) => {
                let _ = writeln!(
                    out,
                    "wrote {} ({} lines)",
                    target.display(),
                    doc.content.lines().count()
                );
            }
            Err(err) => {
                let _ = writeln!(errors, "tipple docs: {}: {err}", target.display());
            }
        }
    }
    let code = if errors.is_empty() { 0 } else { 1 };
    Output {
        stdout: out,
        stderr: errors,
        code,
    }
}

pub fn stale_generated_docs(dir: &Path) -> Vec<String> {
    let mut stale = Vec::new();
    for doc in generated_docs() {
        let target = dir.join(doc.path);
        match std::fs::read_to_string(&target) {
            Ok(existing) if existing == doc.content => {}
            Ok(_) => stale.push(format!("docs/{} is out of date", doc.path)),
            Err(_) => stale.push(format!("docs/{} is missing", doc.path)),
        }
    }
    stale
}

pub fn check_generated_docs(dir: &Path) -> Output {
    let stale = stale_generated_docs(dir);
    if stale.is_empty() {
        return Output {
            stdout: format!(
                "reference docs are up to date ({} files)\n",
                generated_docs().len()
            ),
            stderr: String::new(),
            code: 0,
        };
    }
    let mut out = String::new();
    for line in &stale {
        let _ = writeln!(out, "{line}");
    }
    let _ = writeln!(
        out,
        "run `tipple docs generate --dir {}` and commit the result",
        dir.display()
    );
    Output {
        stdout: out,
        stderr: String::new(),
        code: 1,
    }
}

fn markdown_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_markdown(dir, &mut files);
    files.sort();
    files
}

fn collect_markdown(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_markdown(&path, files);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
            files.push(path);
        }
    }
}

fn markdown_links(content: &str) -> Vec<String> {
    let bytes = content.as_bytes();
    let mut links = Vec::new();
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] == b']' && bytes[index + 1] == b'(' {
            let start = index + 2;
            let mut end = start;
            while end < bytes.len() && bytes[end] != b')' && bytes[end] != b'\n' {
                end += 1;
            }
            if end < bytes.len() && bytes[end] == b')' {
                links.push(content[start..end].trim().to_string());
            }
            index = end;
        } else {
            index += 1;
        }
    }
    links
}

fn check_links(
    file: &Path,
    display: &str,
    markdown_files: &mut usize,
    findings: &mut Vec<DriftFinding>,
) {
    let Ok(content) = std::fs::read_to_string(file) else {
        return;
    };
    *markdown_files += 1;
    let base = file.parent().unwrap_or_else(|| Path::new("."));
    for link in markdown_links(&content) {
        if link.is_empty()
            || link.starts_with('#')
            || link.starts_with("mailto:")
            || link.contains("://")
        {
            continue;
        }
        let target = link.split('#').next().unwrap_or("").trim();
        if target.is_empty() {
            continue;
        }
        if !base.join(target).exists() {
            findings.push(DriftFinding {
                path: display.to_string(),
                message: format!("broken link to `{link}`"),
            });
        }
    }
}

fn documented_commands(content: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in content.lines() {
        for part in line.split('`').skip(1).step_by(2) {
            let part = part.trim();
            if part == "tipple" {
                continue;
            }
            let Some(rest) = part.strip_prefix("tipple ") else {
                continue;
            };
            let Some(token) = rest.split_whitespace().next() else {
                continue;
            };
            if token.starts_with('-') {
                continue;
            }
            if token
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
            {
                names.push(token.to_string());
            }
        }
    }
    names
}

fn top_level_commands() -> BTreeSet<String> {
    Cli::command()
        .get_subcommands()
        .map(|command| command.get_name().to_string())
        .filter(|name| name != "help")
        .collect()
}

pub fn check_docs(dir: &Path) -> DriftReport {
    let mut findings = Vec::new();
    let docs = generated_docs();
    let reference_docs = docs.len();
    for doc in docs {
        let target = dir.join(doc.path);
        let display = target.display().to_string();
        match std::fs::read_to_string(&target) {
            Ok(existing) if existing == doc.content => {}
            Ok(_) => findings.push(DriftFinding {
                path: display,
                message: "reference doc is out of date; run `tipple docs generate`".to_string(),
            }),
            Err(_) => findings.push(DriftFinding {
                path: display,
                message: "reference doc is missing; run `tipple docs generate`".to_string(),
            }),
        }
    }
    let mut markdown_count = 0;
    for file in markdown_files(dir) {
        let display = file.display().to_string();
        check_links(&file, &display, &mut markdown_count, &mut findings);
    }
    if let Some(parent) = dir.parent() {
        let readme = parent.join("README.md");
        if readme.is_file() {
            let display = readme.display().to_string();
            check_links(&readme, &display, &mut markdown_count, &mut findings);
        }
    }
    let commands_doc = dir.join("commands.md");
    let known = top_level_commands();
    let commands_display = commands_doc.display().to_string();
    match std::fs::read_to_string(&commands_doc) {
        Ok(content) => {
            let documented = documented_commands(&content);
            let documented_set: BTreeSet<String> = documented
                .iter()
                .filter(|name| !name.is_empty())
                .cloned()
                .collect();
            let mut reported: BTreeSet<String> = BTreeSet::new();
            for name in &documented_set {
                if !known.contains(name) && reported.insert(name.clone()) {
                    findings.push(DriftFinding {
                        path: commands_display.clone(),
                        message: format!("documents unknown command `tipple {name}`"),
                    });
                }
            }
            for name in &known {
                if documented_set.contains(name) {
                    continue;
                }
                findings.push(DriftFinding {
                    path: commands_display.clone(),
                    message: format!("command `tipple {name}` is not documented"),
                });
            }
        }
        Err(_) => findings.push(DriftFinding {
            path: commands_display.clone(),
            message: "command reference is missing".to_string(),
        }),
    }
    DriftReport {
        findings,
        reference_docs,
        markdown_files: markdown_count,
    }
}

pub fn format_drift_report(report: &DriftReport) -> String {
    let mut out = String::new();
    if report.findings.is_empty() {
        let _ = writeln!(
            out,
            "docs drift: clean ({} reference docs, {} markdown files checked)",
            report.reference_docs, report.markdown_files
        );
        return out;
    }
    let _ = writeln!(
        out,
        "docs drift: {} finding{} ({} reference docs, {} markdown files checked)",
        report.findings.len(),
        if report.findings.len() == 1 { "" } else { "s" },
        report.reference_docs,
        report.markdown_files
    );
    for finding in &report.findings {
        let _ = writeln!(out, "{}: {}", finding.path, finding.message);
    }
    out
}

pub fn drift_report_json(report: &DriftReport) -> String {
    let findings: Vec<serde_json::Value> = report
        .findings
        .iter()
        .map(|finding| {
            serde_json::json!({
                "path": finding.path,
                "message": finding.message,
            })
        })
        .collect();
    let value = serde_json::json!({
        "clean": report.clean(),
        "reference_docs": report.reference_docs,
        "markdown_files": report.markdown_files,
        "findings": findings,
    });
    let mut out = serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string());
    out.push('\n');
    out
}

pub fn check_command(dir: &Path, json: bool) -> Output {
    let report = check_docs(dir);
    let stdout = if json {
        drift_report_json(&report)
    } else {
        format_drift_report(&report)
    };
    let code = if report.clean() { 0 } else { 1 };
    Output {
        stdout,
        stderr: String::new(),
        code,
    }
}

pub fn list_docs() -> Output {
    let mut out = String::new();
    let _ = writeln!(out, "generated reference docs:");
    for doc in generated_docs() {
        let _ = writeln!(out, "  docs/{}", doc.path);
    }
    Output {
        stdout: out,
        stderr: String::new(),
        code: 0,
    }
}

pub fn docs_command(args: DocsArgs) -> Output {
    match args.action {
        None | Some(DocsAction::List) => list_docs(),
        Some(DocsAction::Generate { dir, check }) => generate_docs(&dir, check),
        Some(DocsAction::Check { dir, json }) => check_command(&dir, json),
        Some(DocsAction::Site { dir, out }) => crate::docs_site::site_command(&dir, &out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-docs-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cli_reference_lists_commands_and_flags() {
        let reference = render_cli_reference();
        assert!(reference.starts_with("# Generated CLI reference"));
        assert!(reference.contains("## `tipple run`"));
        assert!(reference.contains("`--max-turns <MAX_TURNS>`"));
        assert!(reference.contains("### `tipple sessions list`"));
        assert!(reference.contains("## Global options"));
        assert!(reference.contains("`--profile <NAME>`"));
    }

    #[test]
    fn tool_reference_lists_builtin_tools() {
        let reference = render_tool_reference();
        assert!(reference.contains("| `read` |"));
        assert!(reference.contains("| `shell` |"));
        assert!(reference.contains("| `issue_list` |"));
    }

    #[test]
    fn slash_reference_lists_tui_commands() {
        let reference = render_slash_reference();
        assert!(reference.contains("| `/agent` |"));
        assert!(reference.contains("| `/quit` |"));
    }

    #[test]
    fn generate_writes_reference_docs() {
        let dir = temp_dir("generate");
        let output = generate_docs(&dir, false);
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(output.stdout.contains("reference/cli.md"));
        assert!(output.stdout.contains("reference/tools.md"));
        assert!(output.stdout.contains("reference/slash-commands.md"));
        for doc in generated_docs() {
            let path = dir.join(doc.path);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), doc.content);
        }
    }

    #[test]
    fn generate_check_reports_stale_and_missing_docs() {
        let dir = temp_dir("gen-check");
        let missing = generate_docs(&dir, true);
        assert_eq!(missing.code, 1);
        assert!(missing.stdout.contains("is missing"));
        generate_docs(&dir, false);
        let clean = generate_docs(&dir, true);
        assert_eq!(clean.code, 0);
        assert!(clean.stdout.contains("up to date"));
        let tools = dir.join(REFERENCE_TOOLS);
        let mut content = std::fs::read_to_string(&tools).unwrap();
        content.push_str("stale row\n");
        std::fs::write(&tools, content).unwrap();
        let stale = generate_docs(&dir, true);
        assert_eq!(stale.code, 1);
        assert!(stale.stdout.contains("reference/tools.md is out of date"));
        assert!(stale.stdout.contains("tipple docs generate"));
    }

    #[test]
    fn check_reports_clean_tree() {
        let dir = temp_dir("clean");
        generate_docs(&dir, false);
        let mut content = String::from("# Commands\n\n## `tipple` (interactive TUI)\n\n");
        for name in top_level_commands() {
            content.push_str(&format!("## `tipple {name}`\n\n"));
        }
        content.push_str("See [tools](reference/tools.md).\n");
        std::fs::write(dir.join("commands.md"), content).unwrap();
        let report = check_docs(&dir);
        assert!(report.clean(), "{}", format_drift_report(&report));
        assert_eq!(report.reference_docs, 3);
    }

    #[test]
    fn check_reports_stale_reference_doc() {
        let dir = temp_dir("stale");
        generate_docs(&dir, false);
        let mut content = String::from("# Commands\n\n## `tipple` (interactive TUI)\n\n");
        for name in top_level_commands() {
            content.push_str(&format!("## `tipple {name}`\n\n"));
        }
        std::fs::write(dir.join("commands.md"), content).unwrap();
        let tools = dir.join(REFERENCE_TOOLS);
        let mut existing = std::fs::read_to_string(&tools).unwrap();
        existing.push_str("| `ghost` | ask | removed tool |\n");
        std::fs::write(&tools, existing).unwrap();
        let report = check_docs(&dir);
        assert!(!report.clean());
        assert!(report.findings.iter().any(|finding| {
            finding.path.ends_with("reference/tools.md") && finding.message.contains("out of date")
        }));
    }

    #[test]
    fn check_reports_unknown_and_undocumented_commands() {
        let dir = temp_dir("commands");
        generate_docs(&dir, false);
        std::fs::write(
            dir.join("commands.md"),
            "## `tipple` (interactive TUI)\n\n## `tipple frobnicate`\n",
        )
        .unwrap();
        let report = check_docs(&dir);
        assert!(report.findings.iter().any(|finding| {
            finding
                .message
                .contains("unknown command `tipple frobnicate`")
        }));
        assert!(report
            .findings
            .iter()
            .any(|finding| finding.message.contains("`tipple run` is not documented")));
    }

    #[test]
    fn check_reports_broken_relative_link() {
        let dir = temp_dir("links");
        generate_docs(&dir, false);
        let mut content = String::from("## `tipple` (interactive TUI)\n\n");
        for name in top_level_commands() {
            content.push_str(&format!("## `tipple {name}`\n\n"));
        }
        content.push_str("See [missing](missing.md) and [web](https://example.com).\n");
        std::fs::write(dir.join("commands.md"), content).unwrap();
        let report = check_docs(&dir);
        assert_eq!(report.findings.len(), 1, "{}", format_drift_report(&report));
        assert!(report.findings[0]
            .message
            .contains("broken link to `missing.md`"));
    }

    #[test]
    fn report_formats_clean_and_dirty() {
        let clean = DriftReport {
            findings: Vec::new(),
            reference_docs: 3,
            markdown_files: 4,
        };
        assert_eq!(
            format_drift_report(&clean),
            "docs drift: clean (3 reference docs, 4 markdown files checked)\n"
        );
        let dirty = DriftReport {
            findings: vec![DriftFinding {
                path: "docs/reference/cli.md".to_string(),
                message: "reference doc is out of date; run `tipple docs generate`".to_string(),
            }],
            reference_docs: 3,
            markdown_files: 4,
        };
        let text = format_drift_report(&dirty);
        assert!(text
            .starts_with("docs drift: 1 finding (3 reference docs, 4 markdown files checked)\n"));
        assert!(text.contains("docs/reference/cli.md: reference doc is out of date"));
        let json = drift_report_json(&dirty);
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["clean"], false);
        assert_eq!(value["findings"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn docs_subcommands_parse() {
        let cli = Cli::try_parse_from(["tipple", "docs", "generate", "--dir", "site"]).unwrap();
        match cli.command {
            Some(crate::Command::Docs(args)) => match args.action {
                Some(DocsAction::Generate { dir, check }) => {
                    assert_eq!(dir, PathBuf::from("site"));
                    assert!(!check);
                }
                other => panic!("unexpected action: {other:?}"),
            },
            other => panic!("unexpected command: {other:?}"),
        }
        let cli = Cli::try_parse_from(["tipple", "docs", "check", "--json"]).unwrap();
        match cli.command {
            Some(crate::Command::Docs(args)) => match args.action {
                Some(DocsAction::Check { dir, json }) => {
                    assert_eq!(dir, PathBuf::from("docs"));
                    assert!(json);
                }
                other => panic!("unexpected action: {other:?}"),
            },
            other => panic!("unexpected command: {other:?}"),
        }
        let cli = Cli::try_parse_from(["tipple", "docs"]).unwrap();
        match cli.command {
            Some(crate::Command::Docs(args)) => assert!(args.action.is_none()),
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
