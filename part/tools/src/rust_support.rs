use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustDiagnostic {
    pub level: String,
    pub message: String,
    pub code: Option<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub rendered: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RustProjectInfo {
    pub root: Option<String>,
    pub edition: Option<String>,
    pub workspace_members: Vec<String>,
    pub packages: Vec<String>,
    pub targets: Vec<String>,
}

pub fn detect_project(cwd: &Path) -> Option<RustProjectInfo> {
    let manifest = cwd.join("Cargo.toml");
    if !manifest.exists() && find_manifest(cwd).is_none() {
        return None;
    }
    let mut info = RustProjectInfo::default();
    if let Ok(output) = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(cwd)
        .output()
    {
        if output.status.success() {
            if let Ok(metadata) = serde_json::from_slice::<Value>(&output.stdout) {
                info.root = metadata
                    .get("workspace_root")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                info.workspace_members = metadata
                    .get("workspace_members")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(packages) = metadata.get("packages").and_then(Value::as_array) {
                    for package in packages {
                        if let Some(name) = package.get("name").and_then(Value::as_str) {
                            info.packages.push(name.to_string());
                        }
                        if let Some(edition) = package.get("edition").and_then(Value::as_str) {
                            if info.edition.is_none() {
                                info.edition = Some(edition.to_string());
                            }
                        }
                        if let Some(targets) = package.get("targets").and_then(Value::as_array) {
                            for target in targets {
                                let kind = target
                                    .get("kind")
                                    .and_then(Value::as_array)
                                    .and_then(|kinds| kinds.first())
                                    .and_then(Value::as_str)
                                    .unwrap_or("lib");
                                let name = target.get("name").and_then(Value::as_str).unwrap_or("");
                                if !name.is_empty() {
                                    info.targets.push(format!("{kind}:{name}"));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if info.root.is_none() {
        info.root = find_manifest(cwd).map(|path| path.display().to_string());
    }
    if info.edition.is_none() {
        if let Ok(text) = std::fs::read_to_string(find_manifest(cwd).unwrap_or(manifest)) {
            info.edition = extract_edition(&text);
        }
    }
    Some(info)
}

fn find_manifest(cwd: &Path) -> Option<PathBuf> {
    for directory in cwd.ancestors() {
        let manifest = directory.join("Cargo.toml");
        if manifest.exists() {
            return Some(manifest);
        }
    }
    None
}

fn extract_edition(manifest: &str) -> Option<String> {
    manifest.lines().find_map(|line| {
        let trimmed = line.trim();
        let rest = trimmed.strip_prefix("edition")?.trim();
        let value = rest.strip_prefix('=')?.trim().trim_matches('"');
        (!value.is_empty()).then(|| value.to_string())
    })
}

pub fn parse_cargo_messages(output: &str) -> Vec<RustDiagnostic> {
    let mut diagnostics = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if value.get("reason").and_then(Value::as_str) != Some("compiler-message") {
            continue;
        }
        let Some(message) = value.get("message") else {
            continue;
        };
        let level = message
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("error")
            .to_string();
        let text = message
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let rendered = message
            .get("rendered")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let code = message
            .get("code")
            .and_then(|code| code.get("code"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let span = message
            .get("spans")
            .and_then(Value::as_array)
            .and_then(|spans| spans.first());
        let file = span
            .and_then(|span| span.get("file_name"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let line = span
            .and_then(|span| span.get("line_start"))
            .and_then(Value::as_u64)
            .map(|value| value as u32);
        let column = span
            .and_then(|span| span.get("column_start"))
            .and_then(Value::as_u64)
            .map(|value| value as u32);
        diagnostics.push(RustDiagnostic {
            level,
            message: text,
            code,
            file,
            line,
            column,
            rendered,
        });
    }
    diagnostics
}

pub fn diagnostics_json(diagnostics: &[RustDiagnostic]) -> Value {
    json!({
        "count": diagnostics.len(),
        "errors": diagnostics.iter().filter(|item| item.level == "error").count(),
        "warnings": diagnostics.iter().filter(|item| item.level == "warning").count(),
        "diagnostics": diagnostics.iter().map(|item| json!({
            "level": item.level,
            "message": item.message,
            "code": item.code,
            "file": item.file,
            "line": item.line,
            "column": item.column,
        })).collect::<Vec<_>>()
    })
}

pub fn run_cargo(cwd: &Path, args: &[String]) -> Result<(bool, String, String), String> {
    let output = Command::new("cargo")
        .args(args)
        .current_dir(cwd)
        .env("CARGO_TERM_COLOR", "never")
        .env("CARGO_TERM_PROGRESS_WHEN", "never")
        .output()
        .map_err(|err| format!("cargo failed to start: {err}"))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

pub async fn lsp_action(
    cwd: &Path,
    action: &str,
    path: &Path,
    line: Option<u32>,
    character: Option<u32>,
) -> Result<Value, String> {
    crate::lsp_support::lsp_action(cwd, action, path, line, character).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cargo_compiler_messages() {
        let output = r#"{"reason":"compiler-message","message":{"level":"error","message":"mismatched types","code":{"code":"E0308"},"rendered":"error[E0308]: mismatched types\n","spans":[{"file_name":"src/main.rs","line_start":4,"column_start":9}]}}
{"reason":"build-finished","success":false}
"#;
        let diagnostics = parse_cargo_messages(output);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code.as_deref(), Some("E0308"));
        assert_eq!(diagnostics[0].file.as_deref(), Some("src/main.rs"));
        assert_eq!(diagnostics[0].line, Some(4));
        let payload = diagnostics_json(&diagnostics);
        assert_eq!(payload["errors"], 1);
    }

    #[test]
    fn detects_project_edition_and_manifest() {
        let dir = std::env::temp_dir().join(format!("tipple-rust-detect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let info = detect_project(&dir).unwrap();
        assert_eq!(info.edition.as_deref(), Some("2021"));
        assert!(info.root.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
