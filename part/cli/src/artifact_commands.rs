use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use clap::Args;
use serde::{Deserialize, Serialize};
use tipple_provider::known_providers;
use tipple_tools::{build_changelog, ChangelogOptions};
use tipple_tui::export_pdf::{render_pdf, PdfLine};
use tipple_tui::theme::{color_to_hex, token_color, ThemeCatalog, DEFAULT_THEME, TOKEN_NAMES};

use crate::Output;

pub const BRAND_BACKGROUND: &str = "#0D1F1A";
pub const BRAND_CARD: &str = "#14523B";
pub const BRAND_ACCENT: &str = "#1F7A4C";
pub const BRAND_TEXT: &str = "#EAF4EE";

#[derive(Args, Debug)]
pub struct ArtifactsArgs {
    #[arg(long, help = "Output directory (default: dist/artifacts)")]
    pub out: Option<PathBuf>,
    #[arg(
        long,
        help = "Start of the changelog range (defaults to the latest tag)"
    )]
    pub from: Option<String>,
    #[arg(long, help = "Version heading for the changelog")]
    pub version: Option<String>,
    #[arg(long, help = "Emit the artifact list as JSON")]
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub name: String,
    pub kind: String,
    pub path: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactsReport {
    pub directory: String,
    pub artifacts: Vec<Artifact>,
}

struct CrateSummary {
    name: String,
    files: usize,
    lines: usize,
    tests: usize,
}

struct RepoSummary {
    crates: Vec<CrateSummary>,
    total_files: usize,
    total_lines: usize,
    total_tests: usize,
}

pub fn requires_key(provider: &str) -> bool {
    !matches!(provider, "ollama" | "llamacpp")
}

pub fn brand_tokens() -> Vec<(String, String)> {
    let theme = ThemeCatalog::builtin().by_name(DEFAULT_THEME);
    TOKEN_NAMES
        .iter()
        .enumerate()
        .map(|(index, name)| {
            (
                name.to_string(),
                color_to_hex(token_color(&theme, index)).to_ascii_uppercase(),
            )
        })
        .collect()
}

pub fn workspace_members(root: &Path) -> Vec<String> {
    let manifest = match std::fs::read_to_string(root.join("Cargo.toml")) {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };
    let mut members = Vec::new();
    let mut in_workspace = false;
    let mut collecting = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_workspace = trimmed == "[workspace]";
            collecting = false;
            continue;
        }
        if !in_workspace {
            continue;
        }
        if collecting {
            for quoted in trimmed.split('"').skip(1).step_by(2) {
                let name = quoted.trim().trim_end_matches('/').to_string();
                if !name.is_empty() {
                    members.push(name);
                }
            }
            if trimmed.contains(']') {
                collecting = false;
            }
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            if key.trim() == "members" {
                for quoted in value.split('"').skip(1).step_by(2) {
                    let name = quoted.trim().trim_end_matches('/').to_string();
                    if !name.is_empty() {
                        members.push(name);
                    }
                }
                collecting = !value.contains(']');
            }
        }
    }
    members.sort();
    members
}

fn summarize_crate(root: &Path, member: &str) -> CrateSummary {
    let dir = root.join(member);
    let name = std::fs::read_to_string(dir.join("Cargo.toml"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.trim().strip_prefix("name"))
                .and_then(|rest| rest.split('"').nth(1).map(str::to_string))
        })
        .unwrap_or_else(|| member.to_string());
    let mut files = 0usize;
    let mut lines = 0usize;
    let mut tests = 0usize;
    collect_rust_stats(&dir, &mut files, &mut lines, &mut tests);
    CrateSummary {
        name,
        files,
        lines,
        tests,
    }
}

fn collect_rust_stats(dir: &Path, files: &mut usize, lines: &mut usize, tests: &mut usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if matches!(name.as_str(), "target" | ".git" | "node_modules") {
                continue;
            }
            collect_rust_stats(&path, files, lines, tests);
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        *files += 1;
        *lines += text.lines().count();
        *tests += text
            .lines()
            .filter(|line| {
                line.trim() == "#[test]" || line.trim_start().starts_with("#[tokio::test")
            })
            .count();
    }
}

pub fn summarize_repo(root: &Path) -> String {
    let members = workspace_members(root);
    let crates: Vec<CrateSummary> = members
        .iter()
        .map(|member| summarize_crate(root, member))
        .collect();
    let summary = RepoSummary {
        total_files: crates.iter().map(|item| item.files).sum(),
        total_lines: crates.iter().map(|item| item.lines).sum(),
        total_tests: crates.iter().map(|item| item.tests).sum(),
        crates,
    };
    let mut out = String::new();
    out.push_str("# Repository report\n\n");
    out.push_str(&format!(
        "Workspace crates: {} · Rust files: {} · Lines: {} · Tests: {}\n\n",
        summary.crates.len(),
        summary.total_files,
        summary.total_lines,
        summary.total_tests
    ));
    out.push_str("## Crates\n\n");
    out.push_str("| Crate | Files | Lines | Tests |\n| --- | --- | --- | --- |\n");
    for item in &summary.crates {
        out.push_str(&format!(
            "| `{}` | {} | {} | {} |\n",
            item.name, item.files, item.lines, item.tests
        ));
    }
    out.push_str("\n## Providers\n\n");
    for provider in known_providers().iter().copied() {
        let key = if requires_key(provider) {
            "key required"
        } else {
            "local server"
        };
        out.push_str(&format!("- `{provider}`: {key}\n"));
    }
    out
}

pub fn render_architecture_svg(crates: &[String]) -> String {
    let columns = 3usize;
    let box_w = 220usize;
    let box_h = 64usize;
    let gap = 24usize;
    let margin = 32usize;
    let rows = crates.len().div_ceil(columns).max(1);
    let width = margin * 2 + columns * box_w + (columns - 1) * gap;
    let height = margin * 2 + 56 + rows * box_h + (rows - 1) * gap;
    let mut svg = String::new();
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\" role=\"img\" aria-label=\"TippleTree workspace crates\">\n"
    ));
    svg.push_str(&format!(
        "  <rect width=\"{width}\" height=\"{height}\" fill=\"{BRAND_BACKGROUND}\"/>\n"
    ));
    svg.push_str(&format!(
        "  <text x=\"{margin}\" y=\"{}\" fill=\"{BRAND_TEXT}\" font-family=\"monospace\" font-size=\"20\">TippleTree workspace</text>\n",
        margin + 24
    ));
    svg.push_str(&format!(
        "  <rect x=\"{margin}\" y=\"{}\" width=\"{}\" height=\"2\" fill=\"{BRAND_ACCENT}\"/>\n",
        margin + 36,
        width - margin * 2
    ));
    for (index, name) in crates.iter().enumerate() {
        let column = index % columns;
        let row = index / columns;
        let x = margin + column * (box_w + gap);
        let y = margin + 56 + row * (box_h + gap);
        svg.push_str(&format!(
            "  <rect x=\"{x}\" y=\"{y}\" width=\"{box_w}\" height=\"{box_h}\" rx=\"8\" ry=\"8\" fill=\"{BRAND_CARD}\" stroke=\"{BRAND_ACCENT}\" stroke-width=\"2\"/>\n"
        ));
        svg.push_str(&format!(
            "  <text x=\"{}\" y=\"{}\" fill=\"{BRAND_TEXT}\" font-family=\"monospace\" font-size=\"14\">{}</text>\n",
            x + 16,
            y + 38,
            escape_xml(name)
        ));
    }
    svg.push_str("</svg>\n");
    svg
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn markdown_to_pdf_lines(markdown: &str) -> Vec<PdfLine> {
    let mut lines = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim_end();
        if let Some(heading) = trimmed.strip_prefix('#') {
            let text = heading.trim_start_matches('#').trim();
            if !text.is_empty() {
                lines.push(PdfLine::heading(text.to_string()));
            }
            continue;
        }
        lines.push(PdfLine::body(trimmed.to_string()));
    }
    lines
}

pub fn render_report_html(
    report: &str,
    artifacts: &[String],
    tokens: &[(String, String)],
) -> String {
    let mut html = String::new();
    html.push_str("<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<title>TippleTree artifacts</title>\n<style>\n:root {\n");
    for (name, value) in tokens {
        html.push_str(&format!("  --{name}: {value};\n"));
    }
    html.push_str(&format!(
        "  --brand-background: {BRAND_BACKGROUND};\n  --brand-card: {BRAND_CARD};\n  --brand-accent: {BRAND_ACCENT};\n  --brand-text: {BRAND_TEXT};\n"
    ));
    html.push_str("}\nbody { background: var(--brand-background); color: var(--brand-text); font-family: monospace; margin: 2rem; }\n");
    html.push_str("h1 { color: var(--accent); }\na { color: var(--brand-accent); }\n.card { background: var(--brand-card); padding: 1rem; margin: 1rem 0; border-radius: 8px; }\n");
    html.push_str("</style>\n</head>\n<body>\n<h1>TippleTree artifacts</h1>\n");
    html.push_str("<div class=\"card\"><h2>Artifacts</h2>\n<ul>\n");
    for name in artifacts {
        html.push_str(&format!("<li><a href=\"{name}\">{name}</a></li>\n"));
    }
    html.push_str("</ul>\n</div>\n<div class=\"card\"><h2>Report</h2>\n<pre>\n");
    html.push_str(&report.replace('&', "&amp;").replace('<', "&lt;"));
    html.push_str("</pre>\n</div>\n</body>\n</html>\n");
    html
}

pub fn build_artifacts(
    root: &Path,
    out_dir: &Path,
    from: Option<&str>,
    version: Option<&str>,
) -> Result<ArtifactsReport, String> {
    std::fs::create_dir_all(out_dir)
        .map_err(|err| format!("failed to create {}: {err}", out_dir.display()))?;
    let members = workspace_members(root);
    let crates: Vec<String> = if members.is_empty() {
        vec!["tippletree".to_string()]
    } else {
        members
    };
    let report = summarize_repo(root);
    let svg = render_architecture_svg(&crates);
    let changelog_options = ChangelogOptions {
        from: from.map(str::to_string),
        version: version.map(str::to_string),
        ..ChangelogOptions::default()
    };
    let changelog = build_changelog(root, &changelog_options)?;
    let mermaid = format!(
        "# Architecture\n\n```mermaid\ngraph TD\n{}\n```\n",
        crates
            .iter()
            .enumerate()
            .map(|(index, name)| format!("  crate{}[{}]", index + 1, name))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let tokens = brand_tokens();
    let mut written: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    written.insert(
        "architecture.svg".to_string(),
        ("diagram".to_string(), svg.into_bytes()),
    );
    written.insert(
        "architecture.md".to_string(),
        ("diagram".to_string(), mermaid.into_bytes()),
    );
    written.insert(
        "report.md".to_string(),
        ("report".to_string(), report.clone().into_bytes()),
    );
    written.insert(
        "changelog.md".to_string(),
        (
            "changelog".to_string(),
            changelog.markdown.clone().into_bytes(),
        ),
    );
    let report_pdf = render_pdf("Repository report", &markdown_to_pdf_lines(&report));
    written.insert("report.pdf".to_string(), ("pdf".to_string(), report_pdf));
    let changelog_pdf = render_pdf("Changelog", &markdown_to_pdf_lines(&changelog.markdown));
    written.insert(
        "changelog.pdf".to_string(),
        ("pdf".to_string(), changelog_pdf),
    );
    let names: Vec<String> = written
        .keys()
        .filter(|name| name.ends_with(".md") || name.ends_with(".svg"))
        .cloned()
        .collect();
    let index = render_report_html(&report, &names, &tokens);
    written.insert(
        "index.html".to_string(),
        ("page".to_string(), index.into_bytes()),
    );
    let mut artifacts = Vec::new();
    for (name, (kind, bytes)) in written {
        let path = out_dir.join(&name);
        std::fs::write(&path, &bytes)
            .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
        artifacts.push(Artifact {
            name,
            kind,
            path: path.to_string_lossy().into_owned(),
            bytes: bytes.len(),
        });
    }
    Ok(ArtifactsReport {
        directory: out_dir.to_string_lossy().into_owned(),
        artifacts,
    })
}

pub fn format_artifacts_report(report: &ArtifactsReport) -> String {
    let mut out = format!("artifacts in {}\n", report.directory);
    for artifact in &report.artifacts {
        out.push_str(&format!(
            "  {:<18} {:<10} {:>7} bytes\n",
            artifact.name, artifact.kind, artifact.bytes
        ));
    }
    out
}

pub fn artifacts_command(args: ArtifactsArgs, cwd: Option<PathBuf>) -> Output {
    let root =
        cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let out_dir = match &args.out {
        Some(path) if path.is_absolute() => path.clone(),
        Some(path) => root.join(path),
        None => root.join("dist/artifacts"),
    };
    match build_artifacts(
        &root,
        &out_dir,
        args.from.as_deref(),
        args.version.as_deref(),
    ) {
        Ok(report) if args.json => match serde_json::to_string_pretty(&report) {
            Ok(json) => Output::ok(format!("{json}\n")),
            Err(err) => Output::error(format!("tipple artifacts: {err}")),
        },
        Ok(report) => Output::ok(format_artifacts_report(&report)),
        Err(err) => Output::error(format!("tipple artifacts: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tipple-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn workspace_fixture(name: &str) -> PathBuf {
        let dir = temp_dir(name);
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.email", "test@example.com"]);
        git(&dir, &["config", "user.name", "Test"]);
        git(&dir, &["config", "commit.gpgsign", "false"]);
        std::fs::create_dir_all(dir.join("part/alpha/src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\n    \"part/alpha\",\n]\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("part/alpha/Cargo.toml"),
            "[package]\nname = \"alpha\"\nversion = \"0.0.1\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("part/alpha/src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\n#[test]\nfn adds() {\n    assert_eq!(add(1, 2), 3);\n}\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for alpha crate"]);
        dir
    }

    #[test]
    fn brand_tokens_carry_theme_colors() {
        let tokens = brand_tokens();
        assert_eq!(tokens.len(), TOKEN_NAMES.len());
        assert!(tokens.iter().any(|(name, _)| name == "accent"));
        for (_, value) in &tokens {
            assert!(value.starts_with('#'), "token {value} is not a hex colour");
            assert_eq!(value.len(), 7);
        }
    }

    #[test]
    fn workspace_members_read_the_manifest() {
        let dir = workspace_fixture("artifacts-members");
        assert_eq!(workspace_members(&dir), vec!["part/alpha".to_string()]);
        assert_eq!(
            workspace_members(&temp_dir("artifacts-nomanifest")),
            Vec::<String>::new()
        );
    }

    #[test]
    fn architecture_svg_uses_the_brand_palette() {
        let svg = render_architecture_svg(&["part/core".to_string(), "part/cli".to_string()]);
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg.contains(BRAND_ACCENT));
        assert!(svg.contains(BRAND_CARD));
        assert!(svg.contains(BRAND_BACKGROUND));
        assert!(svg.contains(BRAND_TEXT));
        assert!(svg.contains("part/core"));
        assert!(svg.contains("part/cli"));
        assert!(svg.ends_with("</svg>\n"));
    }

    #[test]
    fn builds_the_artifact_bundle() {
        let root = workspace_fixture("artifacts-bundle");
        let out = root.join("dist/artifacts");
        let report = build_artifacts(&root, &out, None, Some("0.1.0")).unwrap();
        let names: Vec<&str> = report
            .artifacts
            .iter()
            .map(|artifact| artifact.name.as_str())
            .collect();
        for expected in [
            "architecture.svg",
            "architecture.md",
            "report.md",
            "report.pdf",
            "changelog.md",
            "changelog.pdf",
            "index.html",
        ] {
            assert!(names.contains(&expected), "missing {expected}");
            assert!(out.join(expected).is_file());
        }
        let report_md = std::fs::read_to_string(out.join("report.md")).unwrap();
        assert!(report_md.contains("# Repository report"));
        assert!(report_md.contains("| `alpha` | 1 |"));
        assert!(report_md.contains("`ollama`: local server"));
        assert!(report_md.contains("`openai`: key required"));
        let changelog_md = std::fs::read_to_string(out.join("changelog.md")).unwrap();
        assert!(changelog_md.starts_with("## 0.1.0"));
        let pdf = std::fs::read(out.join("report.pdf")).unwrap();
        assert!(pdf.starts_with(b"%PDF"));
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains("--accent: #"));
        assert!(html.contains(BRAND_ACCENT));
        assert!(html.contains("report.md"));
        let mermaid = std::fs::read_to_string(out.join("architecture.md")).unwrap();
        assert!(mermaid.contains("```mermaid"));
        assert!(mermaid.contains("part/alpha"));
    }

    #[test]
    fn formats_the_artifact_list() {
        let report = ArtifactsReport {
            directory: "dist/artifacts".to_string(),
            artifacts: vec![Artifact {
                name: "report.md".to_string(),
                kind: "report".to_string(),
                path: "dist/artifacts/report.md".to_string(),
                bytes: 42,
            }],
        };
        let text = format_artifacts_report(&report);
        assert!(text.starts_with("artifacts in dist/artifacts"));
        assert!(text.contains("report.md"));
        assert!(text.contains("42 bytes"));
    }
}
