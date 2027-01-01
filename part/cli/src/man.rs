use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, Command};

pub fn page_name(path: &[String]) -> String {
    let mut name = String::from("tipple");
    for part in path {
        name.push('-');
        name.push_str(part);
    }
    name
}

pub fn find_command<'a>(root: &'a Command, path: &[String]) -> Option<&'a Command> {
    let mut current = root;
    for part in path {
        current = current
            .get_subcommands()
            .find(|sub| sub.get_name() == part.as_str() && !sub.is_hide_set())?;
    }
    Some(current)
}

fn collect_paths(command: &Command, prefix: Vec<String>, out: &mut Vec<Vec<String>>) {
    for sub in command.get_subcommands() {
        if sub.is_hide_set() {
            continue;
        }
        let mut path = prefix.clone();
        path.push(sub.get_name().to_string());
        out.push(path.clone());
        collect_paths(sub, path, out);
    }
}

pub fn paths(root: &Command) -> Vec<Vec<String>> {
    let mut out = vec![Vec::new()];
    collect_paths(root, Vec::new(), &mut out);
    out
}

pub fn pages(root: &Command) -> Vec<(String, String)> {
    paths(root)
        .into_iter()
        .filter_map(|path| {
            let page = render_page(root, &path)?;
            Some((page_name(&path), page))
        })
        .collect()
}

pub fn write_pages(root: &Command, dir: &Path) -> io::Result<Vec<PathBuf>> {
    fs::create_dir_all(dir)?;
    let mut written = Vec::new();
    for (name, page) in pages(root) {
        let file = dir.join(format!("{name}.1"));
        fs::write(&file, page)?;
        written.push(file);
    }
    Ok(written)
}

pub fn render_page(root: &Command, path: &[String]) -> Option<String> {
    let command = find_command(root, path)?;
    let name = page_name(path);
    let display = if path.is_empty() {
        "tipple".to_string()
    } else {
        format!("tipple {}", path.join(" "))
    };
    let about = command
        .get_long_about()
        .or_else(|| command.get_about())
        .map(|text| text.to_string())
        .unwrap_or_else(|| "TippleTree coding agent".to_string());
    let summary = command
        .get_about()
        .map(|text| text.to_string())
        .or_else(|| about.lines().next().map(|line| line.to_string()))
        .unwrap_or_else(|| "TippleTree coding agent".to_string());
    let mut out = String::new();
    out.push_str(&format!(
        ".TH \"{}\" \"1\" \"\" \"tipple {}\" \"User Commands\"\n",
        name.to_uppercase(),
        env!("CARGO_PKG_VERSION")
    ));
    out.push_str(".SH NAME\n");
    out.push_str(&format!(
        "{} \\- {}\n",
        escape_inline(&name),
        escape_inline(summary.trim())
    ));
    out.push_str(".SH SYNOPSIS\n");
    out.push_str(".B ");
    out.push_str(&escape_inline(&synopsis(&display, command)));
    out.push('\n');
    out.push_str(".SH DESCRIPTION\n");
    out.push_str(&escape_block(about.trim()));
    out.push('\n');
    let positionals: Vec<&Arg> = command
        .get_arguments()
        .filter(|arg| arg.is_positional() && !arg.is_hide_set())
        .collect();
    if !positionals.is_empty() {
        out.push_str(".SH ARGUMENTS\n");
        render_args(&mut out, &positionals);
    }
    let options: Vec<&Arg> = command
        .get_arguments()
        .filter(|arg| !arg.is_positional() && !arg.is_hide_set() && !arg.is_global_set())
        .collect();
    if !options.is_empty() {
        out.push_str(".SH OPTIONS\n");
        render_args(&mut out, &options);
    }
    let globals: Vec<&Arg> = if path.is_empty() {
        Vec::new()
    } else {
        root.get_arguments()
            .filter(|arg| arg.is_global_set() && !arg.is_hide_set())
            .collect()
    };
    if !globals.is_empty() {
        out.push_str(".SH GLOBAL OPTIONS\n");
        out.push_str("Accepted by every command, before or after the subcommand.\n");
        render_args(&mut out, &globals);
    }
    let subcommands: Vec<&Command> = command
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set())
        .collect();
    if !subcommands.is_empty() {
        out.push_str(".SH COMMANDS\n");
        for sub in subcommands {
            let mut child = path.to_vec();
            child.push(sub.get_name().to_string());
            let child_page = page_name(&child);
            out.push_str(".TP\n");
            out.push_str(".B ");
            out.push_str(&escape_inline(sub.get_name()));
            out.push('\n');
            if let Some(about) = sub.get_about() {
                out.push_str(&escape_block(about.to_string().trim()));
                out.push('\n');
                out.push_str(".br\n");
            }
            out.push_str(&format!("See \\fB{}\\fR(1).\n", escape_inline(&child_page)));
        }
    }
    out.push_str(".SH SEE ALSO\n");
    if path.is_empty() {
        out.push_str("man(1)\n");
    } else if path.len() > 1 {
        out.push_str(&format!(
            "\\fB{}\\fR(1), \\fBtipple\\fR(1)\n",
            escape_inline(&page_name(&path[..path.len() - 1]))
        ));
    } else {
        out.push_str("\\fBtipple\\fR(1)\n");
    }
    Some(out)
}

fn render_args(out: &mut String, args: &[&Arg]) {
    for arg in args {
        let Some(flags) = option_flags(arg) else {
            out.push_str(".TP\n.B ");
            out.push_str(&escape_inline(&value_placeholder(arg)));
            out.push('\n');
            push_help(out, arg);
            continue;
        };
        out.push_str(".TP\n.B ");
        out.push_str(&escape_inline(&flags));
        out.push('\n');
        push_help(out, arg);
    }
}

fn push_help(out: &mut String, arg: &Arg) {
    let help = arg
        .get_long_help()
        .or_else(|| arg.get_help())
        .map(|text| text.to_string())
        .unwrap_or_default();
    let help = help.trim();
    if !help.is_empty() {
        out.push_str(&escape_block(help));
        out.push('\n');
    }
}

fn option_flags(arg: &Arg) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(short) = arg.get_short() {
        parts.push(format!("-{short}"));
    }
    if let Some(long) = arg.get_long() {
        parts.push(format!("--{long}"));
    }
    if parts.is_empty() {
        return None;
    }
    let mut text = parts.join(", ");
    if arg.get_action().takes_values() {
        text.push(' ');
        text.push_str(&value_placeholder(arg));
    }
    Some(text)
}

fn synopsis(display: &str, command: &Command) -> String {
    let mut text = display.to_string();
    if command
        .get_arguments()
        .any(|arg| !arg.is_positional() && !arg.is_hide_set())
    {
        text.push_str(" [OPTIONS]");
    }
    for arg in command
        .get_arguments()
        .filter(|arg| arg.is_positional() && !arg.is_hide_set())
    {
        text.push(' ');
        text.push_str(&value_placeholder(arg));
        if matches!(arg.get_action(), ArgAction::Append) {
            text.push_str("...");
        }
    }
    if command.get_subcommands().any(|sub| !sub.is_hide_set()) {
        text.push_str(" <COMMAND>");
    }
    text
}

fn value_placeholder(arg: &Arg) -> String {
    let names: Vec<String> = match arg.get_value_names() {
        Some(names) if !names.is_empty() => names.iter().map(|name| name.to_string()).collect(),
        _ => vec![arg.get_id().to_string().to_uppercase()],
    };
    let joined = names.join(" ");
    if arg.is_required_set() {
        format!("<{joined}>")
    } else {
        format!("[{joined}]")
    }
}

fn escape_text(text: &str) -> String {
    text.replace('\\', "\\\\").replace('-', "\\-")
}

fn escape_inline(text: &str) -> String {
    escape_text(text)
}

fn escape_block(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.lines() {
        let escaped = escape_text(line);
        if escaped.starts_with('.') || escaped.starts_with('\'') {
            lines.push(format!("\\&{escaped}"));
        } else {
            lines.push(escaped);
        }
    }
    lines.join("\n")
}
