use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git_ops;
use crate::repo_map::{build_repo_map, RepoMap};

const MAX_IMPACT_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactItem {
    pub path: String,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFileImpact {
    pub path: String,
    pub tests: Vec<ImpactItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactReport {
    pub changed: Vec<ChangedFileImpact>,
    pub tests: Vec<String>,
    pub mapped_files: usize,
}

impl ImpactReport {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn untested(&self) -> Vec<&str> {
        self.changed
            .iter()
            .filter(|file| file.tests.is_empty())
            .map(|file| file.path.as_str())
            .collect()
    }

    pub fn format_text(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "test impact · {} changed files · {} tests",
            self.changed.len(),
            self.tests.len()
        ));
        if self.changed.is_empty() {
            lines.push("  no changed files".to_string());
            return lines.join("\n");
        }
        for file in &self.changed {
            lines.push(format!("  {}", file.path));
            if file.tests.is_empty() {
                lines.push("    (no tests mapped)".to_string());
                continue;
            }
            for item in &file.tests {
                lines.push(format!("    {}  [{}]", item.path, item.reasons.join("; ")));
            }
        }
        lines.join("\n")
    }
}

pub fn changed_files_from_git(workspace: &Path) -> Vec<String> {
    match git_ops::status(workspace) {
        Ok(report) => report.entries.into_iter().map(|entry| entry.path).collect(),
        Err(_) => Vec::new(),
    }
}

pub fn impacted_tests(workspace: &Path, changed: &[String]) -> ImpactReport {
    let map = build_repo_map(workspace);
    let normalized: Vec<String> = changed
        .iter()
        .map(|path| normalize_changed(workspace, path))
        .filter(|path| !path.is_empty())
        .collect();
    let mut seen_changed = BTreeSet::new();
    let normalized: Vec<String> = normalized
        .into_iter()
        .filter(|path| seen_changed.insert(path.clone()))
        .collect();
    impact_from_map(workspace, &map, &normalized)
}

pub fn impact_from_map(workspace: &Path, map: &RepoMap, changed: &[String]) -> ImpactReport {
    let known: BTreeSet<String> = map.files.iter().map(|file| file.path.clone()).collect();
    let dependents: BTreeMap<String, Vec<String>> = map
        .files
        .iter()
        .map(|file| (file.path.clone(), file.dependents.clone()))
        .collect();
    let mut test_flags: BTreeMap<String, bool> = BTreeMap::new();
    for path in &known {
        let flag = is_test_path(path) || file_contains_tests(workspace, path);
        test_flags.insert(path.clone(), flag);
    }

    let mut changed_files = Vec::new();
    let mut all_tests: BTreeSet<String> = BTreeSet::new();
    for path in changed {
        let mut reasons: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        if is_test_file(&test_flags, path) {
            reasons
                .entry(path.clone())
                .or_default()
                .insert("changed test file".to_string());
        }
        for candidate in name_candidates(path, &known) {
            if is_test_file(&test_flags, &candidate) {
                reasons
                    .entry(candidate)
                    .or_default()
                    .insert(format!("named test for {path}"));
            }
        }
        let visited = dependents_closure(path, &dependents);
        for dependent in visited {
            if is_test_file(&test_flags, &dependent) {
                reasons
                    .entry(dependent.clone())
                    .or_default()
                    .insert(format!("depends on {path}"));
            }
        }
        let mut items: Vec<ImpactItem> = Vec::new();
        for (test_path, why) in reasons {
            all_tests.insert(test_path.clone());
            items.push(ImpactItem {
                path: test_path,
                reasons: why.into_iter().collect(),
            });
        }
        changed_files.push(ChangedFileImpact {
            path: path.clone(),
            tests: items,
        });
    }

    ImpactReport {
        changed: changed_files,
        tests: all_tests.into_iter().collect(),
        mapped_files: map.files.len(),
    }
}

fn is_test_file(flags: &BTreeMap<String, bool>, path: &str) -> bool {
    flags.get(path).copied().unwrap_or(false)
}

fn dependents_closure(start: &str, dependents: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    queue.push_back((start.to_string(), 0));
    while let Some((path, depth)) = queue.pop_front() {
        if depth >= MAX_IMPACT_DEPTH {
            continue;
        }
        let Some(next) = dependents.get(&path) else {
            continue;
        };
        for dependent in next {
            if dependent == start || !visited.insert(dependent.clone()) {
                continue;
            }
            queue.push_back((dependent.clone(), depth + 1));
        }
    }
    visited.into_iter().collect()
}

fn normalize_changed(workspace: &Path, raw: &str) -> String {
    let mut path = raw.trim().replace('\\', "/");
    let prefix = workspace.to_string_lossy().replace('\\', "/");
    if !prefix.is_empty() {
        let with_slash = format!("{}/", prefix.trim_end_matches('/'));
        if let Some(rest) = path.strip_prefix(&with_slash) {
            path = rest.to_string();
        }
    }
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_string();
    }
    path.trim_start_matches('/').to_string()
}

fn split_dir_name(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", path),
    }
}

fn stem_and_ext(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) => (stem, ext),
        None => (name, ""),
    }
}

fn crate_root_for(dir: &str) -> String {
    let mut current = dir.to_string();
    loop {
        if current.ends_with("/src") {
            return current.trim_end_matches("/src").to_string();
        }
        if current == "src" {
            return String::new();
        }
        if current.is_empty() {
            return String::new();
        }
        current = match current.rsplit_once('/') {
            Some((parent, _)) => parent.to_string(),
            None => String::new(),
        };
    }
}

fn name_candidates(path: &str, known: &BTreeSet<String>) -> Vec<String> {
    let (dir, name) = split_dir_name(path);
    let (stem, ext) = stem_and_ext(name);
    let mut candidates: Vec<String> = Vec::new();
    let join = |base: &str, rest: &str| -> String {
        if base.is_empty() {
            rest.to_string()
        } else {
            format!("{base}/{rest}")
        }
    };
    match ext {
        "rs" => {
            for suffix in ["_test.rs", "_tests.rs"] {
                candidates.push(join(dir, &format!("{stem}{suffix}")));
            }
            candidates.push(join(dir, &format!("{stem}/tests.rs")));
            let crate_root = crate_root_for(dir);
            candidates.push(join(&join(&crate_root, "tests"), &format!("{stem}.rs")));
            candidates.push(join(
                &join(&crate_root, "tests"),
                &format!("{stem}_test.rs"),
            ));
        }
        "ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs" => {
            for suffix in [".test", ".spec"] {
                for ext in ["ts", "tsx", "js", "jsx"] {
                    candidates.push(join(dir, &format!("{stem}{suffix}.{ext}")));
                }
            }
            for suffix in ["", ".test", ".spec"] {
                for ext in ["ts", "tsx", "js"] {
                    candidates.push(join(
                        &join(dir, "__tests__"),
                        &format!("{stem}{suffix}.{ext}"),
                    ));
                }
            }
        }
        "py" => {
            for candidate in [
                format!("test_{stem}.py"),
                format!("{stem}_test.py"),
                format!("test_{stem}.pyi"),
            ] {
                candidates.push(join(dir, &candidate));
                candidates.push(join(&join(dir, "tests"), &candidate));
            }
            for known_path in known {
                let (_, known_name) = split_dir_name(known_path);
                if known_name == format!("test_{stem}.py")
                    || known_name == format!("{stem}_test.py")
                {
                    candidates.push(known_path.clone());
                }
            }
        }
        "go" => {
            candidates.push(join(dir, &format!("{stem}_test.go")));
        }
        _ => {}
    }
    let mut filtered: Vec<String> = Vec::new();
    for candidate in candidates {
        if known.contains(&candidate) && !filtered.contains(&candidate) {
            filtered.push(candidate);
        }
    }
    filtered
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

fn ends_with_ignore_case(text: &str, suffix: &str) -> bool {
    text.len() >= suffix.len()
        && text.as_bytes()[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

fn contains_ignore_case(text: &str, needle: &str) -> bool {
    let bytes = text.as_bytes();
    let needle = needle.as_bytes();
    needle.len() <= bytes.len()
        && bytes
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}

pub fn is_test_path(path: &str) -> bool {
    let mut name = "";
    for part in path.split('/') {
        if part.eq_ignore_ascii_case("tests")
            || part.eq_ignore_ascii_case("test")
            || part.eq_ignore_ascii_case("__tests__")
            || part.eq_ignore_ascii_case("spec")
            || part.eq_ignore_ascii_case("specs")
            || part.eq_ignore_ascii_case("e2e")
        {
            return true;
        }
        name = part;
    }
    if starts_with_ignore_case(name, "test_") || ends_with_ignore_case(name, "_test.go") {
        return true;
    }
    let (stem, _) = stem_and_ext(name);
    stem.eq_ignore_ascii_case("test")
        || stem.eq_ignore_ascii_case("tests")
        || ends_with_ignore_case(stem, "_test")
        || ends_with_ignore_case(stem, "_tests")
        || ends_with_ignore_case(stem, "_spec")
        || ends_with_ignore_case(stem, ".test")
        || ends_with_ignore_case(stem, ".spec")
        || contains_ignore_case(stem, ".test.")
        || contains_ignore_case(stem, ".spec.")
}

fn file_contains_tests(workspace: &Path, relative: &str) -> bool {
    let path = workspace.join(relative);
    let Ok(metadata) = fs::metadata(&path) else {
        return false;
    };
    if metadata.len() > 256 * 1024 {
        return false;
    }
    let Ok(content) = fs::read_to_string(&path) else {
        return false;
    };
    let (_, name) = split_dir_name(relative);
    let (_, ext) = stem_and_ext(name);
    match ext {
        "rs" => content.contains("#[cfg(test)]") || content.contains("#[test]"),
        "py" => content.contains("def test_") || content.contains("class Test"),
        "go" => content.contains("func Test") || content.contains("func Benchmark"),
        "ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs" => {
            content.contains("describe(")
                || content.contains("it(")
                || content.contains("test(")
                || content.contains("expect(")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tipple-impact-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(root: &Path, relative: &str, content: &str) {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn test_paths_classify_regardless_of_case() {
        for path in [
            "tests/a.rs",
            "src/TEST/b.rs",
            "src/__TESTS__/c.tsx",
            "spec/d.rb",
            "e2e/run.ts",
            "pkg/Test_Helper.rs",
            "pkg/helper_TEST.go",
            "pkg/App.Test.js",
            "pkg/app.spec.ts",
            "pkg/app.TEST.unit.rs",
            "pkg/unit_spec.py",
        ] {
            assert!(is_test_path(path), "{path}");
        }
        for path in [
            "src/main.rs",
            "pkg/helper.go",
            "pkg/testing.rs",
            "tests_util/lib.rs",
        ] {
            assert!(!is_test_path(path), "{path}");
        }
    }

    #[test]
    fn rust_changes_map_to_unit_and_integration_tests() {
        let dir = temp_dir("rust");
        write(
            &dir,
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        );
        write(
            &dir,
            "src/main.rs",
            "mod util;\nuse crate::util::run;\nfn main() { run(); }\n#[cfg(test)]\nmod tests {\n#[test]\nfn works() {}\n}\n",
        );
        write(&dir, "src/util.rs", "pub fn run() {}\n");
        write(
            &dir,
            "src/helper.rs",
            "use crate::util::run;\npub fn help() { run(); }\n",
        );
        write(
            &dir,
            "src/helper_test.rs",
            "use crate::util::run;\n#[test]\nfn helper_runs() { run(); }\n",
        );
        write(
            &dir,
            "tests/util_test.rs",
            "use demo::util::run;\n#[test]\nfn integration() {}\n",
        );
        let report = impacted_tests(&dir, &["src/util.rs".to_string()]);
        assert_eq!(
            report.tests,
            vec![
                "src/helper_test.rs".to_string(),
                "src/main.rs".to_string(),
                "tests/util_test.rs".to_string()
            ]
        );
        let util = &report.changed[0];
        let helper = util
            .tests
            .iter()
            .find(|item| item.path == "src/helper_test.rs")
            .unwrap();
        assert!(helper
            .reasons
            .iter()
            .any(|reason| reason == "depends on src/util.rs"));
        let integration = util
            .tests
            .iter()
            .find(|item| item.path == "tests/util_test.rs")
            .unwrap();
        assert!(integration
            .reasons
            .iter()
            .any(|reason| reason.starts_with("named test for src/util.rs")));
        let text = report.format_text();
        assert!(text.contains("src/helper_test.rs"));
        assert!(text.contains("named test for src/util.rs"));
        let main = impacted_tests(&dir, &["src/main.rs".to_string()]);
        assert!(main.tests.contains(&"src/main.rs".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn typescript_python_and_go_changes_find_named_tests() {
        let dir = temp_dir("multi");
        write(&dir, "web/app.ts", "export function run() {}\n");
        write(
            &dir,
            "web/app.test.ts",
            "describe('app', () => { it('runs', () => { expect(true).toBe(true); }); });\n",
        );
        write(&dir, "web/lib.ts", "export function lib() {}\n");
        write(
            &dir,
            "web/__tests__/lib.test.ts",
            "describe('lib', () => {});\n",
        );
        write(&dir, "pkg/calc.py", "def add(a, b):\n    return a + b\n");
        write(
            &dir,
            "tests/test_calc.py",
            "def test_add():\n    assert True\n",
        );
        write(
            &dir,
            "svc/order.go",
            "package svc\nfunc Total() int { return 0 }\n",
        );
        write(
            &dir,
            "svc/order_test.go",
            "package svc\nfunc TestTotal() {}\n",
        );

        let ts = impacted_tests(&dir, &["web/app.ts".to_string()]);
        assert_eq!(ts.tests, vec!["web/app.test.ts".to_string()]);
        let ts_lib = impacted_tests(&dir, &["web/lib.ts".to_string()]);
        assert_eq!(ts_lib.tests, vec!["web/__tests__/lib.test.ts".to_string()]);
        let py = impacted_tests(&dir, &["pkg/calc.py".to_string()]);
        assert_eq!(py.tests, vec!["tests/test_calc.py".to_string()]);
        let go = impacted_tests(&dir, &["svc/order.go".to_string()]);
        assert_eq!(go.tests, vec!["svc/order_test.go".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn changed_test_files_and_unmapped_files_are_reported() {
        let dir = temp_dir("unmapped");
        write(&dir, "docs/readme.md", "# docs\n");
        write(&dir, "src/thing.rs", "pub fn thing() {}\n");
        let report = impacted_tests(&dir, &["docs/readme.md".to_string()]);
        assert!(report.tests.is_empty());
        assert_eq!(report.untested(), vec!["docs/readme.md"]);
        assert!(report.format_text().contains("(no tests mapped)"));
        let json = report.to_json();
        let parsed: ImpactReport = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, report);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalized_paths_accept_absolute_and_dot_prefixes() {
        let dir = temp_dir("paths");
        write(&dir, "src/lib.rs", "pub fn value() -> i32 { 1 }\n");
        write(&dir, "src/lib_test.rs", "#[test]\nfn value_works() {}\n");
        let absolute = dir.join("src/lib.rs");
        let report = impacted_tests(
            &dir,
            &[
                "./src/lib.rs".to_string(),
                absolute.to_string_lossy().to_string(),
            ],
        );
        assert_eq!(report.changed.len(), 1);
        assert_eq!(report.tests, vec!["src/lib_test.rs".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }
}
