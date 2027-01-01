use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

use crate::ast::AstLanguage;
use crate::git_ops;

const MAX_FILE_BYTES: u64 = 256 * 1024;
const DEFAULT_DAYS: usize = 90;
const DEFAULT_LIMIT: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hotspot {
    pub path: String,
    pub language: String,
    pub commits: usize,
    pub lines: usize,
    pub complexity: usize,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HotspotReport {
    pub days: usize,
    pub files: usize,
    pub hotspots: Vec<Hotspot>,
}

impl HotspotReport {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn format_text(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "hotspots · last {} days · {} changed source files · top {}",
            self.days,
            self.files,
            self.hotspots.len()
        ));
        if self.hotspots.is_empty() {
            lines.push("  no changed source files in this window".to_string());
            return lines.join("\n");
        }
        for (index, hotspot) in self.hotspots.iter().enumerate() {
            lines.push(format!(
                "{:>3}. {} [{}] score {:.0} · {} commits · {} lines · complexity {}",
                index + 1,
                hotspot.path,
                hotspot.language,
                hotspot.score,
                hotspot.commits,
                hotspot.lines,
                hotspot.complexity
            ));
        }
        lines.join("\n")
    }
}

pub fn analyze_hotspots(
    workspace: &Path,
    days: usize,
    limit: usize,
    subpath: Option<&str>,
) -> Result<HotspotReport, String> {
    let window = days.max(1);
    let since = format!("--since={window} days ago");
    let mut args = vec![
        "log",
        since.as_str(),
        "--name-only",
        "--pretty=format:",
        "--relative",
    ];
    if let Some(path) = subpath.map(str::trim).filter(|value| !value.is_empty()) {
        args.push("--");
        args.push(path);
    }
    let output = git_ops::run_git(workspace, &args)?;
    let mut churn: BTreeMap<String, usize> = BTreeMap::new();
    for line in output.lines() {
        let path = line.trim();
        if path.is_empty() {
            continue;
        }
        *churn.entry(path.to_string()).or_insert(0) += 1;
    }

    let mut hotspots: Vec<Hotspot> = Vec::new();
    for (path, commits) in &churn {
        let full = workspace.join(path);
        let Ok(metadata) = fs::metadata(&full) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            continue;
        }
        let Some(language) = AstLanguage::from_path(&full) else {
            continue;
        };
        let Ok(source) = fs::read_to_string(&full) else {
            continue;
        };
        let lines = source.lines().count();
        let complexity = cyclomatic_complexity(&source, language, &full);
        let score = (*commits as f64) * (complexity as f64);
        hotspots.push(Hotspot {
            path: path.clone(),
            language: language.id().to_string(),
            commits: *commits,
            lines,
            complexity,
            score,
        });
    }

    hotspots.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| right.commits.cmp(&left.commits))
            .then_with(|| left.path.cmp(&right.path))
    });
    let files = hotspots.len();
    hotspots.truncate(limit.max(1));
    Ok(HotspotReport {
        days: window,
        files,
        hotspots,
    })
}

pub fn cyclomatic_complexity(source: &str, language: AstLanguage, path: &Path) -> usize {
    let mut parser = Parser::new();
    if parser.set_language(&language.grammar(path)).is_err() {
        return 1;
    }
    let Some(tree) = parser.parse(source, None) else {
        return 1;
    };
    let mut complexity = 1usize;
    count_branches(tree.root_node(), language, &mut complexity);
    complexity
}

fn is_branch(kind: &str, language: AstLanguage) -> bool {
    match language {
        AstLanguage::Rust => matches!(
            kind,
            "if_expression"
                | "match_arm"
                | "while_expression"
                | "loop_expression"
                | "for_expression"
        ),
        AstLanguage::TypeScript => matches!(
            kind,
            "if_statement"
                | "for_statement"
                | "for_in_statement"
                | "while_statement"
                | "do_statement"
                | "switch_case"
                | "catch_clause"
                | "ternary_expression"
        ),
        AstLanguage::Python => matches!(
            kind,
            "if_statement"
                | "elif_clause"
                | "for_statement"
                | "while_statement"
                | "except_clause"
                | "conditional_expression"
                | "boolean_operator"
        ),
        AstLanguage::Go => matches!(
            kind,
            "if_statement"
                | "for_statement"
                | "expression_switch_statement"
                | "type_switch_statement"
                | "select_statement"
                | "expression_case"
                | "type_case"
                | "communication_case"
        ),
    }
}

fn count_branches(node: Node, language: AstLanguage, complexity: &mut usize) {
    if is_branch(node.kind(), language) {
        *complexity += 1;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        count_branches(child, language, complexity);
    }
}

pub fn default_days() -> usize {
    DEFAULT_DAYS
}

pub fn default_limit() -> usize {
    DEFAULT_LIMIT
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-hotspots-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.email=test@example.com", "-c", "user.name=Test"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }

    fn write(root: &Path, relative: &str, content: &str) {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn churned_complex_files_rank_as_hotspots() {
        let dir = temp_dir("rank");
        git(&dir, &["init", "-q"]);
        write(&dir, "src/simple.rs", "pub fn simple() -> i32 { 1 }\n");
        write(
            &dir,
            "src/tangled.rs",
            "pub fn tangled(x: i32) -> i32 {\n    let mut total = 0;\n    if x > 0 {\n        for i in 0..x {\n            if i % 2 == 0 {\n                total += i;\n            } else {\n                total -= 1;\n            }\n        }\n    }\n    match total {\n        0 => 1,\n        _ => total,\n    }\n}\n",
        );
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "first"]);
        write(&dir, "src/simple.rs", "pub fn simple() -> i32 { 2 }\n");
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "second"]);
        write(
            &dir,
            "src/tangled.rs",
            "pub fn tangled(x: i32) -> i32 {\n    if x > 0 { 1 } else { 0 }\n}\n",
        );
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "third"]);

        let report = analyze_hotspots(&dir, 30, 10, None).unwrap();
        assert_eq!(report.files, 2);
        assert_eq!(report.hotspots.len(), 2);
        let simple = report
            .hotspots
            .iter()
            .find(|item| item.path == "src/simple.rs")
            .unwrap();
        let tangled = report
            .hotspots
            .iter()
            .find(|item| item.path == "src/tangled.rs")
            .unwrap();
        assert_eq!(simple.commits, 2);
        assert_eq!(tangled.commits, 2);
        assert_eq!(simple.complexity, 1);
        assert!(tangled.complexity >= 5, "complexity {}", tangled.complexity);
        assert!(tangled.score > simple.score);
        assert_eq!(report.hotspots[0].path, "src/tangled.rs");
        let text = report.format_text();
        assert!(text.contains("src/tangled.rs"));
        assert!(text.contains("hotspots"));
        let parsed: HotspotReport = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(parsed, report);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn subpath_filter_and_non_repository_errors_are_reported() {
        let dir = temp_dir("subpath");
        git(&dir, &["init", "-q"]);
        write(&dir, "src/one.rs", "pub fn one() {}\n");
        write(&dir, "lib/two.rs", "pub fn two() {}\n");
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "first"]);
        let filtered = analyze_hotspots(&dir, 30, 10, Some("lib")).unwrap();
        assert_eq!(filtered.files, 1);
        assert_eq!(filtered.hotspots[0].path, "lib/two.rs");
        let plain = temp_dir("nogit");
        assert!(analyze_hotspots(&plain, 30, 10, None).is_err());
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&plain);
    }

    #[test]
    fn complexity_counts_language_branches() {
        assert_eq!(
            cyclomatic_complexity(
                "fn main() { if true { } }\n",
                AstLanguage::Rust,
                Path::new("a.rs")
            ),
            2
        );
        assert_eq!(
            cyclomatic_complexity(
                "export function f(x: number) { if (x) { return 1; } else { return 0; } }\n",
                AstLanguage::TypeScript,
                Path::new("a.ts")
            ),
            2
        );
        assert_eq!(
            cyclomatic_complexity(
                "def f(x):\n    if x:\n        return 1\n    return 0\n",
                AstLanguage::Python,
                Path::new("a.py")
            ),
            2
        );
        assert_eq!(
            cyclomatic_complexity(
                "package p\nfunc f(x int) int {\n\tif x > 0 {\n\t\treturn 1\n\t}\n\treturn 0\n}\n",
                AstLanguage::Go,
                Path::new("a.go")
            ),
            2
        );
    }
}
