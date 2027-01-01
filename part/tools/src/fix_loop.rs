use std::path::Path;

use regex::Regex;
use serde_json::{json, Value};

use crate::test_runner::{run_command, TestCommand};

const DEFAULT_ATTEMPTS: usize = 3;
const DEFAULT_TIMEOUT_MS: u64 = 300_000;
const MAX_STEPS: usize = 12;

#[derive(Debug, Clone)]
pub struct BuildPlan {
    pub label: String,
    pub build: TestCommand,
    pub fixer: Option<TestCommand>,
}

#[derive(Debug, Clone)]
pub struct FixLoopOptions {
    pub build_command: Option<String>,
    pub fix_command: Option<String>,
    pub max_attempts: usize,
    pub timeout_ms: u64,
}

impl Default for FixLoopOptions {
    fn default() -> Self {
        Self {
            build_command: None,
            fix_command: None,
            max_attempts: DEFAULT_ATTEMPTS,
            timeout_ms: DEFAULT_TIMEOUT_MS,
        }
    }
}

fn has_any(cwd: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| cwd.join(name).exists())
}

fn has_eslint_config(cwd: &Path) -> bool {
    has_any(
        cwd,
        &[
            "eslint.config.js",
            "eslint.config.mjs",
            "eslint.config.cjs",
            "eslint.config.ts",
            ".eslintrc",
            ".eslintrc.json",
            ".eslintrc.js",
            ".eslintrc.cjs",
            ".eslintrc.yml",
            ".eslintrc.yaml",
        ],
    )
}

fn command_from(text: &str, label: &str) -> Option<TestCommand> {
    let argv = tipple_config::split_arguments(text);
    let (program, args) = argv.split_first()?;
    Some(TestCommand {
        program: program.clone(),
        args: args.to_vec(),
        label: label.to_string(),
    })
}

pub fn detect_build_plan(
    cwd: &Path,
    build_override: Option<&str>,
    fix_override: Option<&str>,
) -> Option<BuildPlan> {
    let fixer_override = fix_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| command_from(value, "custom fix"));
    if let Some(build) = build_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let build = command_from(build, "custom build")?;
        return Some(BuildPlan {
            label: build.label.clone(),
            build,
            fixer: fixer_override,
        });
    }
    if cwd.join("Cargo.toml").exists() {
        return Some(BuildPlan {
            label: "cargo check".to_string(),
            build: TestCommand {
                program: "cargo".to_string(),
                args: vec![
                    "check".to_string(),
                    "--workspace".to_string(),
                    "--all-targets".to_string(),
                ],
                label: "cargo check".to_string(),
            },
            fixer: fixer_override.or_else(|| {
                Some(TestCommand {
                    program: "cargo".to_string(),
                    args: vec![
                        "fix".to_string(),
                        "--workspace".to_string(),
                        "--all-targets".to_string(),
                        "--allow-dirty".to_string(),
                        "--allow-staged".to_string(),
                    ],
                    label: "cargo fix".to_string(),
                })
            }),
        });
    }
    if cwd.join("go.mod").exists() {
        return Some(BuildPlan {
            label: "go build".to_string(),
            build: TestCommand {
                program: "go".to_string(),
                args: vec!["build".to_string(), "./...".to_string()],
                label: "go build".to_string(),
            },
            fixer: fixer_override.or_else(|| {
                Some(TestCommand {
                    program: "gofmt".to_string(),
                    args: vec!["-w".to_string(), ".".to_string()],
                    label: "gofmt".to_string(),
                })
            }),
        });
    }
    if cwd.join("tsconfig.json").exists() {
        return Some(BuildPlan {
            label: "tsc".to_string(),
            build: TestCommand {
                program: "npx".to_string(),
                args: vec!["tsc".to_string(), "--noEmit".to_string()],
                label: "tsc".to_string(),
            },
            fixer: fixer_override.or_else(|| {
                if has_eslint_config(cwd) {
                    Some(TestCommand {
                        program: "npx".to_string(),
                        args: vec!["eslint".to_string(), ".".to_string(), "--fix".to_string()],
                        label: "eslint --fix".to_string(),
                    })
                } else {
                    None
                }
            }),
        });
    }
    if cwd.join("pyproject.toml").exists()
        || cwd.join("ruff.toml").exists()
        || cwd.join(".ruff.toml").exists()
    {
        return Some(BuildPlan {
            label: "ruff".to_string(),
            build: TestCommand {
                program: "ruff".to_string(),
                args: vec!["check".to_string(), ".".to_string()],
                label: "ruff check".to_string(),
            },
            fixer: fixer_override.or_else(|| {
                Some(TestCommand {
                    program: "ruff".to_string(),
                    args: vec!["check".to_string(), "--fix".to_string(), ".".to_string()],
                    label: "ruff check --fix".to_string(),
                })
            }),
        });
    }
    if cwd.join("package.json").exists() {
        if fixer_override.is_some() {
            return None;
        }
        return Some(BuildPlan {
            label: "npm run build".to_string(),
            build: TestCommand {
                program: "npm".to_string(),
                args: vec!["run".to_string(), "build".to_string()],
                label: "npm run build".to_string(),
            },
            fixer: None,
        });
    }
    None
}

pub fn parse_build_errors(output: &str) -> Vec<String> {
    let go_error = Regex::new(r"^\S+\.go:\d+(:\d+)?:").ok();
    let tsc_error = Regex::new(r"error TS\d+:").ok();
    let mut errors: Vec<String> = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_error = trimmed.starts_with("error[")
            || trimmed.starts_with("error:")
            || trimmed.starts_with("error ")
            || tsc_error
                .as_ref()
                .map(|regex| regex.is_match(trimmed))
                .unwrap_or(false)
            || go_error
                .as_ref()
                .map(|regex| regex.is_match(trimmed))
                .unwrap_or(false)
            || trimmed.to_ascii_lowercase().contains("found ") && trimmed.contains(" error");
        if is_error && !errors.iter().any(|existing| existing == trimmed) {
            errors.push(trimmed.chars().take(240).collect());
        }
    }
    if errors.is_empty() {
        if let Ok(regex) = Regex::new(r"(\d+)\s+errors?") {
            for captures in regex.captures_iter(output) {
                if let Some(count) = captures.get(1) {
                    errors.push(format!("{} errors reported", count.as_str()));
                    break;
                }
            }
        }
    }
    errors
}

fn tail(output: &str, max_chars: usize) -> String {
    let chars: Vec<char> = output.chars().collect();
    if chars.len() <= max_chars {
        return output.to_string();
    }
    chars[chars.len() - max_chars..].iter().collect()
}

pub async fn fix_build(cwd: &Path, options: &FixLoopOptions) -> Result<Value, String> {
    let plan = detect_build_plan(
        cwd,
        options.build_command.as_deref(),
        options.fix_command.as_deref(),
    )
    .ok_or_else(|| {
        "no build command detected (looked for Cargo.toml, go.mod, tsconfig.json, pyproject.toml, package.json); pass command to override"
            .to_string()
    })?;
    let max_attempts = options.max_attempts.clamp(1, 5);
    let mut steps: Vec<Value> = Vec::new();
    let mut attempts = 0usize;
    let mut fixer_runs = 0usize;
    let mut remaining: Vec<String> = Vec::new();
    let mut stopped = "max_attempts".to_string();
    let mut previous_signature: Option<String> = None;
    loop {
        attempts += 1;
        let (ok, output) = run_command(&plan.build, cwd, options.timeout_ms).await?;
        let errors = parse_build_errors(&output);
        steps.push(json!({
            "step": "build",
            "attempt": attempts,
            "command": plan.build.display(),
            "ok": ok,
            "errors": errors.len(),
            "tail": tail(&output, 800),
        }));
        if ok && errors.is_empty() {
            remaining.clear();
            stopped = "fixed".to_string();
            break;
        }
        remaining = errors;
        let signature = remaining.join("\n");
        if previous_signature.as_deref() == Some(signature.as_str()) {
            stopped = "no_progress".to_string();
            break;
        }
        previous_signature = Some(signature);
        if attempts >= max_attempts {
            stopped = "max_attempts".to_string();
            break;
        }
        let Some(fixer) = &plan.fixer else {
            stopped = "no_fixer".to_string();
            break;
        };
        if steps.len() >= MAX_STEPS {
            stopped = "max_attempts".to_string();
            break;
        }
        fixer_runs += 1;
        let (fixer_ok, fixer_output) = run_command(fixer, cwd, options.timeout_ms).await?;
        steps.push(json!({
            "step": "fix",
            "attempt": attempts,
            "command": fixer.display(),
            "ok": fixer_ok,
            "tail": tail(&fixer_output, 800),
        }));
    }
    Ok(json!({
        "ok": stopped == "fixed",
        "label": plan.label,
        "build_command": plan.build.display(),
        "fix_command": plan.fixer.as_ref().map(|fixer| fixer.display()),
        "attempts": attempts,
        "fixer_runs": fixer_runs,
        "error_count": remaining.len(),
        "remaining": remaining.iter().take(30).collect::<Vec<_>>(),
        "stopped": stopped,
        "steps": steps,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-fix-loop-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[test]
    fn detects_cargo_go_ts_and_python_build_plans() {
        let root = temp_dir("detect");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let plan = detect_build_plan(&root, None, None).unwrap();
        assert_eq!(plan.label, "cargo check");
        assert_eq!(
            plan.build.display(),
            "cargo check --workspace --all-targets"
        );
        assert!(plan.fixer.unwrap().display().contains("cargo fix"));

        let go = temp_dir("detect-go");
        std::fs::write(go.join("go.mod"), "module example.com/demo\n").unwrap();
        let plan = detect_build_plan(&go, None, None).unwrap();
        assert_eq!(plan.build.display(), "go build ./...");
        assert_eq!(plan.fixer.unwrap().display(), "gofmt -w .");

        let ts = temp_dir("detect-ts");
        std::fs::write(ts.join("tsconfig.json"), "{}").unwrap();
        std::fs::write(ts.join("eslint.config.js"), "export default []").unwrap();
        let plan = detect_build_plan(&ts, None, None).unwrap();
        assert_eq!(plan.build.display(), "npx tsc --noEmit");
        assert_eq!(plan.fixer.unwrap().display(), "npx eslint . --fix");

        let py = temp_dir("detect-py");
        std::fs::write(py.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
        let plan = detect_build_plan(&py, None, None).unwrap();
        assert_eq!(plan.build.display(), "ruff check .");

        let empty = temp_dir("detect-empty");
        assert!(detect_build_plan(&empty, None, None).is_none());
        for dir in [root, go, ts, py, empty] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn parses_build_error_lines() {
        let cargo = "error[E0425]: cannot find value `x` in this scope\nerror: could not compile `demo` (lib) due to 1 previous error\nwarning: unused variable\n";
        let errors = parse_build_errors(cargo);
        assert_eq!(errors.len(), 2);
        assert!(errors[0].starts_with("error[E0425]"));
        let tsc =
            "src/app.ts(3,5): error TS2322: Type 'string' is not assignable to type 'number'.\n";
        assert_eq!(parse_build_errors(tsc).len(), 1);
        let go = "# example.com/demo\n./main.go:5:2: undefined: foo\nFAIL\texample.com/demo [build failed]\n";
        let go_errors = parse_build_errors(go);
        assert_eq!(go_errors.len(), 1);
        assert!(go_errors[0].contains("main.go:5:2"));
        let ruff = "Found 3 errors.\n";
        assert_eq!(
            parse_build_errors(ruff),
            vec!["Found 3 errors.".to_string()]
        );
    }

    #[tokio::test]
    async fn fixer_repairs_the_build_and_loop_stops_on_success() {
        let root = temp_dir("loop");
        write_script(
            &root,
            "build.sh",
            "#!/bin/sh\nif [ -f fixed.flag ]; then echo 'build ok'; exit 0; fi\necho 'error: broken thing'\nexit 1\n",
        );
        write_script(
            &root,
            "fix.sh",
            "#!/bin/sh\necho 'fixing'\ntouch fixed.flag\n",
        );
        let options = FixLoopOptions {
            build_command: Some("sh build.sh".to_string()),
            fix_command: Some("sh fix.sh".to_string()),
            max_attempts: 3,
            timeout_ms: 10_000,
        };
        let report = fix_build(&root, &options).await.unwrap();
        assert_eq!(report["ok"], json!(true));
        assert_eq!(report["stopped"], json!("fixed"));
        assert_eq!(report["attempts"], json!(2));
        assert_eq!(report["fixer_runs"], json!(1));
        assert_eq!(report["error_count"], json!(0));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn stops_when_the_fixer_makes_no_progress() {
        let root = temp_dir("noprogress");
        write_script(
            &root,
            "build.sh",
            "#!/bin/sh\necho 'error: still broken'\nexit 1\n",
        );
        write_script(&root, "fix.sh", "#!/bin/sh\necho 'nothing to do'\n");
        let options = FixLoopOptions {
            build_command: Some("sh build.sh".to_string()),
            fix_command: Some("sh fix.sh".to_string()),
            max_attempts: 5,
            timeout_ms: 10_000,
        };
        let report = fix_build(&root, &options).await.unwrap();
        assert_eq!(report["ok"], json!(false));
        assert_eq!(report["stopped"], json!("no_progress"));
        assert_eq!(report["attempts"], json!(2));
        assert_eq!(report["error_count"], json!(1));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn reports_missing_build_command() {
        let root = temp_dir("none");
        let error = fix_build(&root, &FixLoopOptions::default())
            .await
            .unwrap_err();
        assert!(error.contains("no build command detected"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
