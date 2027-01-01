use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use crate::Output;

pub struct SitePage {
    pub source: PathBuf,
    pub output: String,
    pub title: String,
}

pub struct SiteBuild {
    pub pages: Vec<SitePage>,
    pub written: Vec<PathBuf>,
}

pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "section".to_string()
    } else {
        out
    }
}

fn page_title(source: &Path) -> String {
    if let Ok(content) = std::fs::read_to_string(source) {
        for line in content.lines() {
            if let Some(heading) = line.trim().strip_prefix("# ") {
                return heading.trim().to_string();
            }
        }
    }
    source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(|stem| stem.replace('-', " "))
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "Documentation".to_string())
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

pub fn collect_pages(docs_dir: &Path) -> Vec<SitePage> {
    let mut pages = Vec::new();
    if let Some(root) = docs_dir.parent() {
        let readme = root.join("README.md");
        if readme.is_file() {
            pages.push(SitePage {
                source: readme.clone(),
                output: "index.html".to_string(),
                title: "Overview".to_string(),
            });
        }
        for extra in ["CHANGELOG.md", "THIRD-PARTY-NOTICES.md"] {
            let path = root.join(extra);
            if path.is_file() {
                pages.push(SitePage {
                    source: path.clone(),
                    output: extra.replace(".md", ".html"),
                    title: page_title(&path),
                });
            }
        }
    }
    let mut sources = Vec::new();
    collect_markdown(docs_dir, &mut sources);
    for source in sources {
        let relative = source.strip_prefix(docs_dir).unwrap_or(&source);
        let output = relative
            .with_extension("html")
            .to_string_lossy()
            .replace('\\', "/");
        let title = page_title(&source);
        pages.push(SitePage {
            source,
            output,
            title,
        });
    }
    pages
}

fn normalize(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                if parts.last().map(|part| part != "..").unwrap_or(false) {
                    parts.pop();
                } else {
                    parts.push("..".to_string());
                }
            }
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::RootDir | Component::Prefix(_) => {}
        }
    }
    parts.join("/")
}

fn parent_of(output: &str) -> String {
    match output.rsplit_once('/') {
        Some((parent, _)) => parent.to_string(),
        None => String::new(),
    }
}

fn depth_of(output: &str) -> usize {
    output.matches('/').count()
}

fn relative_href(from_output: &str, to_output: &str) -> String {
    let from_parts: Vec<&str> = from_output.split('/').collect();
    let to_parts: Vec<&str> = to_output.split('/').collect();
    let from_dir = &from_parts[..from_parts.len() - 1];
    let to_dir = &to_parts[..to_parts.len() - 1];
    let mut common = 0;
    while common < from_dir.len() && common < to_dir.len() && from_dir[common] == to_dir[common] {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_dir.len() {
        parts.push("..".to_string());
    }
    for part in &to_parts[common..] {
        parts.push(part.to_string());
    }
    parts.join("/")
}

pub fn rewrite_link(target: &str, page_output: &str) -> String {
    let trimmed = target.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with("mailto:")
        || trimmed.contains("://")
    {
        return trimmed.to_string();
    }
    let (path_part, fragment) = match trimmed.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (trimmed, None),
    };
    let page_dir = parent_of(page_output);
    let joined = if page_dir.is_empty() {
        PathBuf::from(path_part)
    } else {
        Path::new(&page_dir).join(path_part)
    };
    let mut mapped = normalize(&joined);
    while let Some(rest) = mapped.strip_prefix("../") {
        mapped = rest.to_string();
    }
    if mapped == ".." {
        mapped = String::new();
    }
    if let Some(rest) = mapped.strip_prefix("docs/") {
        mapped = rest.to_string();
    }
    let file_name = mapped.rsplit('/').next().unwrap_or("");
    if file_name == "README.md" {
        mapped = "index.html".to_string();
    } else if let Some(stem) = mapped.strip_suffix(".md") {
        mapped = format!("{stem}.html");
    }
    let href = relative_href(page_output, &mapped);
    match fragment {
        Some(fragment) => format!("{href}#{fragment}"),
        None => href,
    }
}

fn parse_link(text: &str) -> Option<(String, String, usize)> {
    if !text.starts_with('[') {
        return None;
    }
    let close = text.find(']')?;
    if !text[close + 1..].starts_with('(') {
        return None;
    }
    let end = text[close + 2..].find(')')?;
    let label = text[1..close].to_string();
    let target = text[close + 2..close + 2 + end].trim().to_string();
    Some((label, target, close + 2 + end + 1))
}

pub fn render_inline(text: &str, page_output: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'`' {
            if let Some(end) = text[index + 1..].find('`') {
                let code = &text[index + 1..index + 1 + end];
                let _ = write!(out, "<code>{}</code>", escape_html(code));
                index = index + 1 + end + 1;
                continue;
            }
        }
        if byte == b'!' && index + 1 < bytes.len() && bytes[index + 1] == b'[' {
            if let Some((alt, target, consumed)) = parse_link(&text[index + 1..]) {
                let href = rewrite_link(&target, page_output);
                let _ = write!(
                    out,
                    "<img alt=\"{}\" src=\"{}\">",
                    escape_html(&alt),
                    escape_html(&href)
                );
                index += 1 + consumed;
                continue;
            }
        }
        if byte == b'[' {
            if let Some((label, target, consumed)) = parse_link(&text[index..]) {
                let href = rewrite_link(&target, page_output);
                let _ = write!(
                    out,
                    "<a href=\"{}\">{}</a>",
                    escape_html(&href),
                    render_inline(&label, page_output)
                );
                index += consumed;
                continue;
            }
        }
        if byte == b'*' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
            if let Some(end) = text[index + 2..].find("**") {
                let strong = &text[index + 2..index + 2 + end];
                let _ = write!(
                    out,
                    "<strong>{}</strong>",
                    render_inline(strong, page_output)
                );
                index = index + 2 + end + 2;
                continue;
            }
        }
        let ch = text[index..].chars().next().unwrap_or(' ');
        out.push_str(&escape_html(&ch.to_string()));
        index += ch.len_utf8();
    }
    out
}

fn heading_line(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|ch| *ch == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &line[level..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    Some((level, rest.trim()))
}

fn indent_of(line: &str) -> usize {
    let mut indent = 0;
    for ch in line.chars() {
        match ch {
            ' ' => indent += 1,
            '\t' => indent += 4,
            _ => break,
        }
    }
    indent
}

fn is_ordered(line: &str) -> bool {
    let trimmed = line.trim_start();
    let digits = trimmed.chars().take_while(|ch| ch.is_ascii_digit()).count();
    digits > 0 && trimmed[digits..].starts_with(". ")
}

fn is_list_item(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("+ ")
        || is_ordered(line)
}

fn list_item_text(line: &str) -> String {
    let trimmed = line.trim_start();
    if is_ordered(line) {
        let digits = trimmed.chars().take_while(|ch| ch.is_ascii_digit()).count();
        return trimmed[digits + 2..].trim().to_string();
    }
    trimmed[2..].trim().to_string()
}

fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.starts_with('|') {
        return false;
    }
    let cells = split_row(trimmed);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            !cell.is_empty()
                && cell.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')
                && cell.contains('-')
        })
}

fn split_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            current.push('|');
            chars.next();
            continue;
        }
        if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
            continue;
        }
        current.push(ch);
    }
    cells.push(current.trim().to_string());
    cells
}

fn render_list(lines: &[&str], index: &mut usize, base_indent: usize, page_output: &str) -> String {
    let ordered = is_ordered(lines[*index]);
    let mut out = String::new();
    out.push_str(if ordered { "<ol>\n" } else { "<ul>\n" });
    while *index < lines.len() {
        let line = lines[*index];
        let trimmed = line.trim();
        if trimmed.is_empty() || !is_list_item(line) {
            break;
        }
        let indent = indent_of(line);
        if indent != base_indent {
            break;
        }
        let mut content = list_item_text(line);
        *index += 1;
        while *index < lines.len() {
            let next = lines[*index];
            let next_trimmed = next.trim();
            if next_trimmed.is_empty() || is_list_item(next) {
                break;
            }
            if indent_of(next) > base_indent {
                content.push(' ');
                content.push_str(next_trimmed);
                *index += 1;
            } else {
                break;
            }
        }
        let mut item = format!("<li>{}", render_inline(&content, page_output));
        if *index < lines.len()
            && is_list_item(lines[*index])
            && indent_of(lines[*index]) > base_indent
        {
            let nested_indent = indent_of(lines[*index]);
            item.push_str(&render_list(lines, index, nested_indent, page_output));
        }
        item.push_str("</li>\n");
        out.push_str(&item);
    }
    out.push_str(if ordered { "</ol>\n" } else { "</ul>\n" });
    out
}

fn starts_block(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty()
        || trimmed.starts_with("```")
        || trimmed.starts_with('#')
        || trimmed.starts_with('|')
        || trimmed.starts_with('>')
        || trimmed == "---"
        || trimmed == "***"
        || is_list_item(line)
}

pub fn render_markdown(text: &str, page_output: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if trimmed.starts_with("```") {
            let lang = trimmed.trim_start_matches('`').trim().to_string();
            let mut code = String::new();
            index += 1;
            while index < lines.len() && !lines[index].trim().starts_with("```") {
                code.push_str(lines[index]);
                code.push('\n');
                index += 1;
            }
            index += 1;
            if lang.is_empty() {
                let _ = writeln!(out, "<pre><code>{}</code></pre>", escape_html(&code));
            } else {
                let _ = writeln!(
                    out,
                    "<pre><code class=\"language-{}\">{}</code></pre>",
                    escape_html(&lang),
                    escape_html(&code)
                );
            }
            continue;
        }
        if let Some((level, heading)) = heading_line(trimmed) {
            let _ = writeln!(
                out,
                "<h{level} id=\"{}\">{}</h{level}>",
                slug(heading),
                render_inline(heading, page_output)
            );
            index += 1;
            continue;
        }
        if trimmed == "---" || trimmed == "***" {
            out.push_str("<hr>\n");
            index += 1;
            continue;
        }
        if trimmed.starts_with('|')
            && index + 1 < lines.len()
            && is_table_separator(lines[index + 1])
        {
            let header = split_row(trimmed);
            index += 2;
            let mut rows = Vec::new();
            while index < lines.len() && lines[index].trim().starts_with('|') {
                rows.push(split_row(lines[index].trim()));
                index += 1;
            }
            out.push_str("<table>\n<thead><tr>");
            for cell in &header {
                let _ = write!(out, "<th>{}</th>", render_inline(cell, page_output));
            }
            out.push_str("</tr></thead>\n<tbody>\n");
            for row in rows {
                out.push_str("<tr>");
                for cell in &row {
                    let _ = write!(out, "<td>{}</td>", render_inline(cell, page_output));
                }
                out.push_str("</tr>\n");
            }
            out.push_str("</tbody>\n</table>\n");
            continue;
        }
        if trimmed.starts_with('>') {
            let mut quoted = Vec::new();
            while index < lines.len() && lines[index].trim().starts_with('>') {
                let inner = lines[index]
                    .trim()
                    .trim_start_matches('>')
                    .trim_start()
                    .to_string();
                quoted.push(inner);
                index += 1;
            }
            let joined = quoted.join("\n");
            let _ = writeln!(
                out,
                "<blockquote>\n{}</blockquote>",
                render_markdown(&joined, page_output)
            );
            continue;
        }
        if is_list_item(line) {
            let indent = indent_of(line);
            out.push_str(&render_list(&lines, &mut index, indent, page_output));
            continue;
        }
        let mut paragraph = vec![trimmed.to_string()];
        index += 1;
        while index < lines.len() && !starts_block(lines[index]) {
            paragraph.push(lines[index].trim().to_string());
            index += 1;
        }
        let _ = writeln!(
            out,
            "<p>{}</p>",
            render_inline(&paragraph.join(" "), page_output)
        );
    }
    out
}

pub fn site_css() -> &'static str {
    r#"*{box-sizing:border-box}
body{margin:0;font-family:system-ui,-apple-system,"Segoe UI",sans-serif;line-height:1.6;color:#1f2a24;background:#f6f8f5}
a{color:#1d6b45}
.site-header{padding:1rem 1.5rem;background:#173a2a;color:#f2f7f3}
.site-header .brand{color:#f2f7f3;font-weight:700;text-decoration:none;letter-spacing:.02em}
.layout{display:flex;align-items:flex-start;max-width:1200px;margin:0 auto}
.site-nav{flex:0 0 240px;padding:1.25rem 1rem;font-size:.95rem}
.site-nav a{display:block;padding:.25rem .5rem;border-radius:6px;text-decoration:none;color:#26463a}
.site-nav a:hover{background:#e2ece4}
.site-nav a.active{background:#d3e6d9;font-weight:600}
.content{flex:1;min-width:0;padding:1.25rem 2rem 3rem;background:#fff;border-left:1px solid #e1e8e2;min-height:100vh}
.content h1,.content h2,.content h3,.content h4{margin:1.6em 0 .6em;line-height:1.25}
.content h1{margin-top:.4em;font-size:2rem}
.content h2{font-size:1.4rem;border-bottom:1px solid #e1e8e2;padding-bottom:.3em}
.content h3{font-size:1.15rem}
.content p{margin:.7em 0}
.content code{background:#eef3ef;padding:.1em .35em;border-radius:4px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:.9em}
.content pre{background:#12261d;color:#e5f2e9;padding:1rem;border-radius:8px;overflow-x:auto}
.content pre code{background:none;color:inherit;padding:0}
.content table{border-collapse:collapse;width:100%;margin:1rem 0;font-size:.92rem}
.content th,.content td{border:1px solid #dfe7e1;padding:.4rem .6rem;text-align:left;vertical-align:top}
.content th{background:#f0f5f1}
.content blockquote{margin:1rem 0;padding:.2rem 1rem;border-left:4px solid #b8d2c1;background:#f6faf7}
.site-footer{padding:1rem 1.5rem;text-align:center;font-size:.85rem;color:#5b6f62}
@media (max-width:760px){.layout{display:block}.site-nav{flex:none;border-bottom:1px solid #e1e8e2}.content{border-left:none;padding:1rem 1rem 2rem}}
"#
}

fn nav_html(current: &SitePage, pages: &[SitePage]) -> String {
    let mut nav = String::new();
    for page in pages {
        let href = relative_href(&current.output, &page.output);
        let active = if page.output == current.output {
            " class=\"active\""
        } else {
            ""
        };
        let _ = writeln!(
            nav,
            "      <a href=\"{}\"{}>{}</a>",
            escape_html(&href),
            active,
            escape_html(&page.title)
        );
    }
    nav
}

pub fn render_site_page(page: &SitePage, pages: &[SitePage]) -> String {
    let content = std::fs::read_to_string(&page.source).unwrap_or_default();
    let body = render_markdown(&content, &page.output);
    let root = "../".repeat(depth_of(&page.output));
    let nav = nav_html(page, pages);
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{title} | TippleTree docs</title>\n<link rel=\"stylesheet\" href=\"{root}style.css\">\n</head>\n<body>\n<header class=\"site-header\"><a class=\"brand\" href=\"{root}index.html\">TippleTree</a></header>\n<div class=\"layout\">\n<nav class=\"site-nav\">\n{nav}</nav>\n<main class=\"content\">\n{body}</main>\n</div>\n<footer class=\"site-footer\">Built by <code>tipple docs site</code>.</footer>\n</body>\n</html>\n",
        title = escape_html(&page.title),
    )
}

fn headings_of(source: &Path) -> Vec<String> {
    let content = std::fs::read_to_string(source).unwrap_or_default();
    let mut headings = Vec::new();
    for line in content.lines() {
        if let Some((_, heading)) = heading_line(line.trim()) {
            let heading = heading.trim().to_string();
            if !heading.is_empty() {
                headings.push(heading);
            }
        }
    }
    headings
}

pub fn search_index(pages: &[SitePage]) -> String {
    let entries: Vec<serde_json::Value> = pages
        .iter()
        .map(|page| {
            serde_json::json!({
                "title": page.title,
                "path": page.output,
                "headings": headings_of(&page.source),
            })
        })
        .collect();
    let value = serde_json::json!({ "pages": entries });
    let mut out = serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string());
    out.push('\n');
    out
}

pub fn build_site(docs_dir: &Path, out_dir: &Path) -> Result<SiteBuild, String> {
    let pages = collect_pages(docs_dir);
    if pages.is_empty() {
        return Err(format!(
            "no markdown docs found under {}",
            docs_dir.display()
        ));
    }
    std::fs::create_dir_all(out_dir).map_err(|err| format!("{}: {err}", out_dir.display()))?;
    let mut written = Vec::new();
    let css_path = out_dir.join("style.css");
    std::fs::write(&css_path, site_css())
        .map_err(|err| format!("{}: {err}", css_path.display()))?;
    written.push(css_path);
    if let Some(root) = docs_dir.parent() {
        let license = root.join("LICENSE");
        if license.is_file() {
            let target = out_dir.join("LICENSE");
            if let Ok(bytes) = std::fs::read(&license) {
                if std::fs::write(&target, bytes).is_ok() {
                    written.push(target);
                }
            }
        }
    }
    let index_path = out_dir.join("search-index.json");
    std::fs::write(&index_path, search_index(&pages))
        .map_err(|err| format!("{}: {err}", index_path.display()))?;
    written.push(index_path);
    for page in &pages {
        let target = out_dir.join(&page.output);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("{}: {err}", parent.display()))?;
        }
        std::fs::write(&target, render_site_page(page, &pages))
            .map_err(|err| format!("{}: {err}", target.display()))?;
        written.push(target);
    }
    Ok(SiteBuild { pages, written })
}

pub fn site_command(dir: &Path, out: &Path) -> Output {
    match build_site(dir, out) {
        Ok(build) => {
            let mut stdout = String::new();
            for path in &build.written {
                let _ = writeln!(stdout, "wrote {}", path.display());
            }
            let _ = writeln!(
                stdout,
                "built {} pages from {} into {}",
                build.pages.len(),
                dir.display(),
                out.display()
            );
            Output {
                stdout,
                stderr: String::new(),
                code: 0,
            }
        }
        Err(err) => Output {
            stdout: String::new(),
            stderr: format!("tipple docs site: {err}\n"),
            code: 1,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-site-{label}-{}-{}",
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
    fn escape_html_escapes_markup() {
        assert_eq!(
            escape_html("<a href=\"x\">&</a>"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&lt;/a&gt;"
        );
    }

    #[test]
    fn renders_headings_paragraphs_and_inline() {
        let html = render_markdown(
            "# Title\n\nSome `code` and **bold** and [link](other.md).\nLine two.\n",
            "page.html",
        );
        assert!(html.contains("<h1 id=\"title\">Title</h1>"));
        assert!(html.contains("<code>code</code>"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<a href=\"other.html\">link</a>"));
        assert!(html.contains("<p>Some "));
        assert!(html.contains("Line two.</p>"));
    }

    #[test]
    fn renders_code_blocks_and_tables() {
        let markdown = "```sh\ntipple run\n```\n\n| Flag | Meaning |\n| --- | --- |\n| `--json` | JSON output |\n";
        let html = render_markdown(markdown, "page.html");
        assert!(html.contains("<pre><code class=\"language-sh\">tipple run\n</code></pre>"));
        assert!(html.contains("<table>"));
        assert!(html.contains("<th>Flag</th>"));
        assert!(html.contains("<td><code>--json</code></td>"));
        assert!(html.contains("<td>JSON output</td>"));
    }

    #[test]
    fn renders_nested_lists_and_blockquotes() {
        let markdown = "- one\n- two\n  - nested\n\n> quoted line\n";
        let html = render_markdown(markdown, "page.html");
        assert!(html.contains("<li>one</li>"));
        assert!(html.contains("<li>two<ul>"));
        assert!(html.contains("<li>nested</li>"));
        assert!(html.contains("<blockquote>"));
        assert!(html.contains("<p>quoted line</p>"));
    }

    #[test]
    fn rewrites_relative_markdown_links() {
        assert_eq!(
            rewrite_link("safeguard.md", "commands.html"),
            "safeguard.html"
        );
        assert_eq!(
            rewrite_link("../commands.md#tipple-docs", "reference/cli.html"),
            "../commands.html#tipple-docs"
        );
        assert_eq!(
            rewrite_link("docs/commands.md", "index.html"),
            "commands.html"
        );
        assert_eq!(
            rewrite_link("docs/reference/tools.md", "index.html"),
            "reference/tools.html"
        );
        assert_eq!(rewrite_link("../README.md", "commands.html"), "index.html");
        assert_eq!(
            rewrite_link("../THIRD-PARTY-NOTICES.md", "architecture.html"),
            "THIRD-PARTY-NOTICES.html"
        );
        assert_eq!(
            rewrite_link("https://example.com/x.md", "commands.html"),
            "https://example.com/x.md"
        );
        assert_eq!(rewrite_link("#anchor", "commands.html"), "#anchor");
    }

    #[test]
    fn relative_href_walks_directories() {
        assert_eq!(
            relative_href("index.html", "commands.html"),
            "commands.html"
        );
        assert_eq!(relative_href("commands.html", "index.html"), "index.html");
        assert_eq!(
            relative_href("reference/cli.html", "commands.html"),
            "../commands.html"
        );
        assert_eq!(
            relative_href("reference/cli.html", "reference/tools.html"),
            "tools.html"
        );
    }

    #[test]
    fn build_site_writes_pages_nav_css_and_search_index() {
        let root = temp_dir("build");
        let docs = root.join("docs");
        std::fs::create_dir_all(docs.join("reference")).unwrap();
        std::fs::write(
            root.join("README.md"),
            "# TippleTree\n\nSee [commands](docs/commands.md).\n",
        )
        .unwrap();
        std::fs::write(
            docs.join("commands.md"),
            "# Commands\n\nRun [tools](reference/tools.md).\n",
        )
        .unwrap();
        std::fs::write(docs.join("reference/index.md"), "# Reference\n").unwrap();
        std::fs::write(docs.join("reference/tools.md"), "# Tools\n").unwrap();
        let out = root.join("site");
        let build = build_site(&docs, &out).unwrap();
        assert_eq!(build.pages.len(), 4);
        assert!(out.join("index.html").is_file());
        assert!(out.join("style.css").is_file());
        assert!(out.join("commands.html").is_file());
        assert!(out.join("reference/tools.html").is_file());
        let index = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(index.contains("href=\"commands.html\""));
        assert!(index.contains("href=\"style.css\""));
        let nested = std::fs::read_to_string(out.join("reference/tools.html")).unwrap();
        assert!(nested.contains("href=\"../commands.html\""));
        assert!(nested.contains("href=\"../style.css\""));
        let commands = std::fs::read_to_string(out.join("commands.html")).unwrap();
        assert!(commands.contains("href=\"reference/tools.html\""));
        let search = std::fs::read_to_string(out.join("search-index.json")).unwrap();
        let value: serde_json::Value = serde_json::from_str(&search).unwrap();
        assert_eq!(value["pages"].as_array().unwrap().len(), 4);
        assert!(search.contains("reference/tools.html"));
    }

    #[test]
    fn site_command_reports_missing_docs() {
        let root = temp_dir("missing");
        let output = site_command(&root.join("docs"), &root.join("site"));
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("no markdown docs found"));
    }
}
