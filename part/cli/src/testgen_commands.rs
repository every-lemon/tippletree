use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use tipple_provider::Provider;
use tipple_tools::quality::{self, CoverageFile};

use crate::run::{
    apply_agent_instructions, apply_agent_tools, loop_config, resolve_agent, select_model,
    select_provider, stream_agent_with_history_images, tool_registry_in,
};
use crate::{load_config, Output, TestgenArgs};

pub const TESTGEN_AGENT: &str = "testgen";
pub const DEFAULT_TOP: usize = 5;
pub const DEFAULT_MAX_TURNS: usize = 30;

fn percent_of(summary: &Value) -> f64 {
    summary
        .get("percent")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

pub fn format_plan(summary: &Value, files: &[CoverageFile]) -> String {
    let tool = summary
        .get("tool")
        .and_then(Value::as_str)
        .unwrap_or("coverage");
    let mut text = format!("coverage: {:.1}% via {tool}\n", percent_of(summary));
    if files.is_empty() {
        text.push_str("priority files: none\n");
        return text;
    }
    text.push_str("priority files:\n");
    for file in files {
        let gaps = quality::format_gap_ranges(&file.gaps);
        if gaps.is_empty() {
            text.push_str(&format!(
                "  {} {:.1}% ({}/{})\n",
                file.file, file.percent, file.covered, file.total
            ));
        } else {
            text.push_str(&format!(
                "  {} {:.1}% ({}/{}) uncovered: {}\n",
                file.file, file.percent, file.covered, file.total, gaps
            ));
        }
    }
    text
}

pub fn build_prompt(summary: &Value, files: &[CoverageFile], target: Option<f64>) -> String {
    let mut prompt = String::new();
    prompt.push_str("Coverage-guided test generation.\n\n");
    prompt.push_str(&format!(
        "Current line coverage: {:.1}%.\n",
        percent_of(summary)
    ));
    if let Some(target) = target {
        prompt.push_str(&format!("Target line coverage: {target:.1}%.\n"));
    }
    prompt.push_str("\nPriority files (lowest coverage first):\n");
    if files.is_empty() {
        prompt.push_str("- none reported\n");
    }
    for file in files {
        let gaps = quality::format_gap_ranges(&file.gaps);
        if gaps.is_empty() {
            prompt.push_str(&format!(
                "- {}: {:.1}% ({}/{} lines covered)\n",
                file.file, file.percent, file.covered, file.total
            ));
        } else {
            prompt.push_str(&format!(
                "- {}: {:.1}% ({}/{} lines covered), uncovered lines: {}\n",
                file.file, file.percent, file.covered, file.total, gaps
            ));
        }
    }
    prompt.push_str(
        "\nInstructions:\n\
         1. Read each priority file and the code paths in the uncovered line ranges.\n\
         2. Add focused tests to the project's test files (or new test files beside them) that exercise those ranges, their edge cases, and error paths; match the project's test framework and style.\n\
         3. Do not modify production source files. If a path cannot be tested without changing production code, explain why instead.\n\
         4. Run the test suite and the coverage tool to confirm the new tests pass and coverage improves.\n\
         5. Finish with a short summary naming the tests you added and what they cover.\n",
    );
    prompt
}

fn coverage_override(args_command: Option<&str>, config_command: &str) -> Option<String> {
    args_command
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let trimmed = config_command.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
}

pub async fn testgen_command(args: TestgenArgs, demo: bool) -> Output {
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let coverage_command = coverage_override(None, &config.tools.coverage.command);
    let before = match quality::run_coverage(
        &cwd,
        coverage_command.as_deref(),
        config.tools.coverage.timeout,
    )
    .await
    {
        Ok(summary) => summary,
        Err(message) => return Output::error(format!("tipple: testgen: {message}")),
    };
    let files = quality::coverage_files(&before);
    let priority = quality::priority_files(&files, &args.paths, args.top.unwrap_or(DEFAULT_TOP));
    let plan = format_plan(&before, &priority);
    let prompt = build_prompt(&before, &priority, args.target);
    if args.dry_run {
        return Output::ok(format!("{plan}prompt:\n{prompt}"));
    }
    let (mut stdout, mut stderr, code) = match run_testgen_agent(
        &config,
        &cwd,
        prompt,
        args.provider.as_deref(),
        args.model.as_deref(),
        args.max_turns,
        demo,
    )
    .await
    {
        Ok(run) => run,
        Err(output) => return output,
    };
    if code != 0 {
        return Output {
            stdout,
            stderr,
            code,
        };
    }
    if !stdout.is_empty() && !stdout.ends_with('\n') {
        stdout.push('\n');
    }
    if !stderr.is_empty() && !stderr.ends_with('\n') {
        stderr.push('\n');
    }
    stdout.push('\n');
    stdout.push_str(&plan);
    let mut exit_code = 0;
    if !args.no_verify {
        match quality::run_coverage(
            &cwd,
            coverage_command.as_deref(),
            config.tools.coverage.timeout,
        )
        .await
        {
            Ok(after) => {
                let before_percent = percent_of(&before);
                let after_percent = percent_of(&after);
                stdout.push_str(&format!(
                    "coverage after tests: {:.1}% ({:+.1} points)\n",
                    after_percent,
                    after_percent - before_percent
                ));
                let improved: Vec<String> = quality::coverage_files(&after)
                    .iter()
                    .filter_map(|file| {
                        let previous = files.iter().find(|item| item.file == file.file)?;
                        if file.percent > previous.percent + 0.05 {
                            Some(format!(
                                "  {} {:.1}% -> {:.1}%",
                                file.file, previous.percent, file.percent
                            ))
                        } else {
                            None
                        }
                    })
                    .collect();
                if !improved.is_empty() {
                    stdout.push_str("improved files:\n");
                    for line in improved {
                        stdout.push_str(&line);
                        stdout.push('\n');
                    }
                }
                if let Some(target) = args.target {
                    if after_percent + 0.05 < target {
                        exit_code = 1;
                        stderr.push_str(&format!(
                            "tipple: coverage {after_percent:.1}% is below the target {target:.1}%\n"
                        ));
                    }
                }
            }
            Err(message) => {
                stderr.push_str(&format!("warning: coverage re-check failed: {message}\n"));
            }
        }
    }
    Output {
        stdout,
        stderr,
        code: exit_code,
    }
}

pub async fn run_testgen_agent(
    config: &tipple_config::Config,
    cwd: &std::path::Path,
    prompt: String,
    provider_override: Option<&str>,
    model_override: Option<&str>,
    max_turns_override: Option<usize>,
    demo: bool,
) -> Result<(String, String, i32), Output> {
    let selection = match resolve_agent(cwd, Some(TESTGEN_AGENT)) {
        Ok(selection) => selection,
        Err(err) => return Err(Output::error(format!("tipple: {err}"))),
    };
    let (provider_name, provider, model): (String, Arc<dyn Provider>, String) = if demo {
        (
            tipple_tui::demo::DEMO_PROVIDER.to_string(),
            Arc::new(tipple_tui::demo::DemoProvider),
            tipple_tui::demo::DEMO_MODEL.to_string(),
        )
    } else {
        let registry = tipple_provider::ProviderRegistry::from_config(config);
        let available = registry.names();
        let provider_name = select_provider(
            config,
            &available,
            provider_override.or(selection.provider.as_deref()),
        );
        let provider = match registry.resolve(&provider_name) {
            Ok(provider) => provider,
            Err(err) => {
                return Err(crate::friendly_error_output(
                    &err.to_string(),
                    Some(&provider_name),
                    false,
                ))
            }
        };
        let model = select_model(
            config,
            &provider_name,
            model_override.or(selection.model.as_deref()),
        );
        (provider_name, provider, model)
    };
    let max_turns = max_turns_override.unwrap_or(DEFAULT_MAX_TURNS);
    let tools = apply_agent_tools(tool_registry_in(config, cwd), &selection);
    let loop_cfg = apply_agent_instructions(
        loop_config(&provider_name, &model, max_turns)
            .with_model_roles(&config.roles)
            .with_fallback_models(config.general.fallback_models.clone()),
        &tools,
        &selection,
    );
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = stream_agent_with_history_images(
        provider,
        tools,
        loop_cfg,
        cwd.to_path_buf(),
        Vec::new(),
        prompt,
        Vec::new(),
        false,
        false,
        None,
        None,
        &mut out,
        &mut err,
    )
    .await;
    let stdout = String::from_utf8_lossy(&out).into_owned();
    let stderr = String::from_utf8_lossy(&err).into_owned();
    Ok((stdout, stderr, code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample(
        file: &str,
        percent: f64,
        covered: u64,
        total: u64,
        gaps: Vec<(u32, u32)>,
    ) -> CoverageFile {
        CoverageFile {
            file: file.to_string(),
            percent,
            covered,
            total,
            gaps,
        }
    }

    #[test]
    fn percent_of_reads_number_and_defaults_to_zero() {
        assert_eq!(percent_of(&json!({ "percent": 87.5 })), 87.5);
        assert_eq!(percent_of(&json!({})), 0.0);
        assert_eq!(percent_of(&json!({ "percent": "high" })), 0.0);
    }

    #[test]
    fn format_plan_reports_tool_and_no_files() {
        let text = format_plan(&json!({ "percent": 64.2, "tool": "llvm-cov" }), &[]);
        assert_eq!(text, "coverage: 64.2% via llvm-cov\npriority files: none\n");
    }

    #[test]
    fn format_plan_defaults_tool_and_lists_gaps() {
        let files = vec![
            sample("src/a.rs", 50.0, 5, 10, vec![(3, 4), (8, 8)]),
            sample("src/b.rs", 100.0, 4, 4, vec![]),
        ];
        let text = format_plan(&json!({ "percent": 60.0 }), &files);
        assert!(text.starts_with("coverage: 60.0% via coverage\npriority files:\n"));
        assert!(text.contains("  src/a.rs 50.0% (5/10) uncovered: 3-4, 8\n"));
        assert!(text.contains("  src/b.rs 100.0% (4/4)\n"));
    }

    #[test]
    fn build_prompt_lists_target_and_uncovered_lines() {
        let files = vec![sample("src/a.rs", 50.0, 5, 10, vec![(3, 4)])];
        let prompt = build_prompt(&json!({ "percent": 66.0 }), &files, Some(80.0));
        assert!(prompt.contains("Current line coverage: 66.0%.\n"));
        assert!(prompt.contains("Target line coverage: 80.0%.\n"));
        assert!(prompt.contains("- src/a.rs: 50.0% (5/10 lines covered), uncovered lines: 3-4\n"));
        assert!(prompt.contains("Instructions:\n"));
    }

    #[test]
    fn build_prompt_omits_target_and_marks_empty_files() {
        let prompt = build_prompt(&json!({}), &[], None);
        assert!(!prompt.contains("Target line coverage"));
        assert!(prompt.contains("- none reported\n"));
    }

    #[test]
    fn coverage_override_prefers_argument_then_config() {
        assert_eq!(
            coverage_override(Some(" cargo llvm-cov "), "other").as_deref(),
            Some("cargo llvm-cov")
        );
        assert_eq!(
            coverage_override(Some("   "), "cargo tarpaulin").as_deref(),
            Some("cargo tarpaulin")
        );
        assert_eq!(
            coverage_override(None, "  cargo llvm-cov  ").as_deref(),
            Some("cargo llvm-cov")
        );
        assert_eq!(coverage_override(None, "   "), None);
        assert_eq!(coverage_override(Some(""), ""), None);
    }
}
