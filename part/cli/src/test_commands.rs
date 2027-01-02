use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tipple_tools::quality;
use tipple_tools::test_loop::{
    next_step, LoopMeasurement, LoopOptions, LoopStep, LoopStop, UncoveredGap,
};
use tipple_tools::test_runner;
use tipple_tools::test_selection::{self, TargetKind, TestSelection};

use crate::testgen_commands::run_testgen_agent;
use crate::{
    load_config, Output, TestAction, TestAffectedArgs, TestArgs, TestLoopArgs, TestWatchArgs,
};

const TEST_TIMEOUT_MS: u64 = 300_000;

pub async fn test_command(args: TestArgs) -> Output {
    match args.action {
        TestAction::Affected(affected) => affected_command(affected).await,
        TestAction::Loop(loop_args) => loop_command(loop_args).await,
        TestAction::Watch(watch_args) => test_watch_command(watch_args).await,
    }
}

fn selection_json(selection: &TestSelection) -> Value {
    json!({
        "changed": selection.changed,
        "ignored": selection.ignored,
        "fallback": selection.fallback,
        "targets": selection
            .targets
            .iter()
            .map(|target| json!({
                "label": target.label(),
                "kind": target.kind,
                "reason": target.reason,
            }))
            .collect::<Vec<_>>(),
    })
}

async fn affected_command(args: TestAffectedArgs) -> Output {
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let changed = test_selection::changed_files(&cwd, args.base.as_deref());
    if changed.is_empty() {
        if args.json {
            return Output::ok(format!(
                "{}\n",
                serde_json::to_string_pretty(&json!({
                    "changed": [],
                    "ignored": [],
                    "fallback": false,
                    "targets": [],
                    "results": [],
                    "ok": true,
                }))
                .unwrap_or_else(|_| "{}".to_string())
            ));
        }
        return Output::ok("test affected: no changed files\n".to_string());
    }
    let files = test_selection::repo_files(&cwd);
    let packages = test_selection::discover_packages(&cwd, &files);
    let selection = test_selection::select_targets(&changed, &files, &packages);
    let run_full_suite = selection.fallback || selection.targets.is_empty();
    let plan_text = if run_full_suite {
        if selection.fallback {
            "no test target matched every changed file; running the full test suite\n".to_string()
        } else {
            "no code files changed; nothing to run\n".to_string()
        }
    } else {
        let mut text = String::new();
        for target in &selection.targets {
            text.push_str(&format!("- {} ({})\n", target.label(), target.reason));
        }
        text
    };
    let mut text = format!(
        "test affected: {} changed file(s)\n{plan_text}",
        selection.changed.len()
    );
    if args.dry_run {
        if args.json {
            return Output::ok(format!(
                "{}\n",
                serde_json::to_string_pretty(&selection_json(&selection))
                    .unwrap_or_else(|_| "{}".to_string())
            ));
        }
        return Output::ok(text);
    }
    let mut results: Vec<Value> = Vec::new();
    let mut all_ok = true;
    if run_full_suite && !selection.fallback && selection.targets.is_empty() {
        if args.json {
            return Output::ok(format!(
                "{}\n",
                serde_json::to_string_pretty(&json!({
                    "changed": selection.changed,
                    "ignored": selection.ignored,
                    "fallback": false,
                    "targets": [],
                    "results": [],
                    "ok": true,
                }))
                .unwrap_or_else(|_| "{}".to_string())
            ));
        }
        return Output::ok(text);
    }
    if run_full_suite {
        match test_runner::run_tests(&cwd, None, args.test_command.as_deref(), TEST_TIMEOUT_MS)
            .await
        {
            Ok(result) => {
                let ok = result["ok"].as_bool().unwrap_or(false);
                all_ok = all_ok && ok;
                text.push_str(&format!(
                    "{}: {}\n",
                    if ok { "PASS" } else { "FAIL" },
                    result["command"].as_str().unwrap_or("test runner")
                ));
                results.push(json!({
                    "label": "full test suite",
                    "ok": ok,
                    "runner": result["runner"],
                    "command": result["command"],
                    "passed": result["passed"],
                    "failed": result["failed"],
                    "output_tail": result["output_tail"],
                }));
            }
            Err(message) => {
                all_ok = false;
                text.push_str(&format!("FAIL: {message}\n"));
                results.push(json!({"label": "full test suite", "ok": false, "error": message}));
            }
        }
    } else {
        for target in &selection.targets {
            let (outcome, command) = match &target.kind {
                TargetKind::Cargo { package, test } => {
                    let command = match test {
                        Some(test) => format!("cargo test -p {package} --test {test}"),
                        None => format!("cargo test -p {package}"),
                    };
                    let outcome =
                        test_runner::run_tests(&cwd, None, Some(command.as_str()), TEST_TIMEOUT_MS)
                            .await;
                    (outcome, command)
                }
                TargetKind::File { .. } => {
                    let filter = target.filter();
                    let outcome =
                        test_runner::run_tests(&cwd, filter.as_deref(), None, TEST_TIMEOUT_MS)
                            .await;
                    (outcome, target.label())
                }
            };
            match outcome {
                Ok(result) => {
                    let ok = result["ok"].as_bool().unwrap_or(false);
                    all_ok = all_ok && ok;
                    text.push_str(&format!(
                        "{}: {command}\n",
                        if ok { "PASS" } else { "FAIL" }
                    ));
                    results.push(json!({
                        "label": target.label(),
                        "ok": ok,
                        "runner": result["runner"],
                        "command": result["command"],
                        "passed": result["passed"],
                        "failed": result["failed"],
                        "output_tail": result["output_tail"],
                    }));
                }
                Err(message) => {
                    all_ok = false;
                    text.push_str(&format!("FAIL: {command} ({message})\n"));
                    results.push(json!({
                        "label": target.label(),
                        "ok": false,
                        "error": message,
                    }));
                }
            }
        }
    }
    let _ = &config;
    if args.json {
        let value = json!({
            "changed": selection.changed,
            "ignored": selection.ignored,
            "fallback": selection.fallback,
            "targets": selection
                .targets
                .iter()
                .map(|target| json!({
                    "label": target.label(),
                    "kind": target.kind,
                    "reason": target.reason,
                }))
                .collect::<Vec<_>>(),
            "results": results,
            "ok": all_ok,
        });
        let body = serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string());
        return Output {
            stdout: format!("{body}\n"),
            stderr: String::new(),
            code: if all_ok { 0 } else { 1 },
        };
    }
    Output {
        stdout: text,
        stderr: String::new(),
        code: if all_ok { 0 } else { 1 },
    }
}

fn failing_names(report: &Value) -> Vec<String> {
    report
        .get("failures")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

async fn await_change(
    cwd: &std::path::Path,
    snapshot: &mut std::collections::BTreeMap<String, (u64, u64, u64)>,
    poll: Duration,
    debounce: Duration,
) {
    loop {
        tokio::time::sleep(poll).await;
        let current = crate::watch_commands::snapshot_tree(cwd);
        if current == *snapshot {
            continue;
        }
        let mut stable = current;
        let window = debounce.saturating_mul(10).max(Duration::from_millis(200));
        let started = Instant::now();
        loop {
            tokio::time::sleep(debounce).await;
            let again = crate::watch_commands::snapshot_tree(cwd);
            if again == stable || started.elapsed() >= window {
                stable = again;
                break;
            }
            stable = again;
        }
        *snapshot = stable;
        return;
    }
}

async fn test_watch_command(args: TestWatchArgs) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if test_runner::detect_test_command(&cwd, None, None).is_none() {
        return Output::error("tipple test watch: no test runner detected".to_string());
    }
    let timeout_ms = args.timeout_secs.max(1).saturating_mul(1000);
    let poll = Duration::from_millis(args.poll_ms.max(10));
    let debounce = Duration::from_millis(args.debounce_ms.max(1));
    let mut snapshot = crate::watch_commands::snapshot_tree(&cwd);
    let mut failing: Vec<String> = Vec::new();
    let mut transcript = String::new();
    let mut runs = 0usize;
    let mut last_green = true;
    loop {
        runs += 1;
        let narrowed = if failing.is_empty() {
            None
        } else {
            test_runner::failing_test_command(&cwd, None, &failing)
        };
        let outcome = match &narrowed {
            Some(command) => {
                transcript.push_str(&format!(
                    "test watch: run {runs} reruns {} failing test(s): {command}\n",
                    failing.len()
                ));
                test_runner::run_tests(&cwd, None, Some(command.as_str()), timeout_ms).await
            }
            None => test_runner::run_tests(&cwd, None, None, timeout_ms).await,
        };
        match outcome {
            Ok(report) => {
                let ok = report["ok"].as_bool().unwrap_or(false);
                let passed = report["passed"].as_u64().unwrap_or(0);
                let failed = report["failed"].as_u64().unwrap_or(0);
                last_green = ok;
                failing = failing_names(&report);
                transcript.push_str(&format!(
                    "test watch: run {runs} {} ({passed} passed, {failed} failed)\n",
                    if ok { "pass" } else { "fail" }
                ));
                for failure in &failing {
                    transcript.push_str(&format!("  failing: {failure}\n"));
                }
            }
            Err(message) => {
                last_green = false;
                transcript.push_str(&format!("test watch: run {runs} error: {message}\n"));
            }
        }
        if args.max_runs > 0 && runs >= args.max_runs {
            break;
        }
        snapshot = crate::watch_commands::snapshot_tree(&cwd);
        await_change(&cwd, &mut snapshot, poll, debounce).await;
    }
    Output {
        stdout: transcript,
        stderr: String::new(),
        code: if last_green { 0 } else { 1 },
    }
}

fn build_loop_prompt(gaps: &[UncoveredGap], target: Option<f64>) -> String {
    let mut prompt =
        String::from("Close the coverage gaps in the files that were just edited.\n\n");
    if let Some(target) = target {
        prompt.push_str(&format!(
            "Goal: raise overall line coverage to at least {target:.1}%.\n\n"
        ));
    }
    prompt.push_str("Uncovered line ranges in the edited files:\n");
    if gaps.is_empty() {
        prompt.push_str("- none reported\n");
    }
    for gap in gaps {
        prompt.push_str(&format!(
            "- {}: {:.1}% covered, uncovered lines: {}\n",
            gap.file, gap.percent, gap.ranges
        ));
    }
    prompt.push_str(
        "\nInstructions:\n\
         1. Read each listed file and the uncovered line ranges.\n\
         2. Add focused tests that exercise those lines, their edge cases, and error paths.\n\
         3. Do not modify production source files unless a path cannot be tested otherwise, and explain why.\n\
         4. Run the test suite and the coverage tool to confirm the new tests pass and coverage improves.\n\
         5. Finish with a short summary naming the tests you added and the lines they cover.\n",
    );
    prompt
}

fn loop_json(options: &LoopOptions, iterations: &[Value], stop: &LoopStop) -> Value {
    json!({
        "target": options.target,
        "max_iterations": options.max_iterations,
        "changed_files": options.changed_files,
        "iterations": iterations,
        "stop": stop.describe(),
        "ok": stop.exit_code() == 0,
    })
}

async fn loop_command(args: TestLoopArgs) -> Output {
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let changed_files = if args.file.is_empty() {
        test_selection::changed_files(&cwd, args.base.as_deref())
    } else {
        args.file.clone()
    };
    if changed_files.is_empty() {
        return Output::ok("test loop: no changed files to report coverage gaps for\n".to_string());
    }
    let options = LoopOptions {
        target: args.target.unwrap_or(0.0),
        max_iterations: args.max_iterations.unwrap_or(3),
        min_delta: 0.1,
        changed_files: changed_files.clone(),
    };
    let coverage_command = args
        .coverage_command
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let configured = config.tools.coverage.command.trim();
            if configured.is_empty() {
                None
            } else {
                Some(configured.to_string())
            }
        });
    let mut text = format!(
        "coverage loop: target {} | max iterations {} | files: {}\n",
        if options.target > 0.0 {
            format!("{:.1}%", options.target)
        } else {
            "none".to_string()
        },
        options.max_iterations,
        changed_files.join(", ")
    );
    let mut iterations: Vec<Value> = Vec::new();
    let mut previous_percent: Option<f64> = None;
    let mut stop = LoopStop::IterationLimit { percent: 0.0 };
    for iteration in 1..=options.max_iterations.max(1) {
        let tests_failed = match test_runner::run_tests(&cwd, None, None, TEST_TIMEOUT_MS).await {
            Ok(result) => !result["ok"].as_bool().unwrap_or(false),
            Err(_) => true,
        };
        let summary = match quality::run_coverage(
            &cwd,
            coverage_command.as_deref(),
            config.tools.coverage.timeout,
        )
        .await
        {
            Ok(summary) => summary,
            Err(message) => return Output::error(format!("tipple: test loop: {message}")),
        };
        let measurement = LoopMeasurement::from_summary(&summary, tests_failed);
        let gaps = measurement.edited_gaps(&options.changed_files);
        text.push_str(&format!(
            "iteration {iteration}: {:.1}% coverage, {} gap file(s)\n",
            measurement.percent,
            gaps.len()
        ));
        for gap in &gaps {
            text.push_str(&format!(
                "  {} {:.1}% uncovered lines: {}\n",
                gap.file, gap.percent, gap.ranges
            ));
        }
        iterations.push(json!({
            "iteration": iteration,
            "percent": measurement.percent,
            "tests_failed": tests_failed,
            "gaps": gaps,
        }));
        let step = next_step(iteration, previous_percent, &measurement, &options);
        match step {
            LoopStep::Stop(reason) => {
                stop = reason;
                break;
            }
            LoopStep::Continue => {}
        }
        previous_percent = Some(measurement.percent);
        if args.no_agent {
            stop = LoopStop::IterationLimit {
                percent: measurement.percent,
            };
            break;
        }
        let prompt = build_loop_prompt(&gaps, args.target);
        match run_testgen_agent(
            &config,
            &cwd,
            prompt,
            args.provider.as_deref(),
            args.model.as_deref(),
            None,
            false,
        )
        .await
        {
            Ok((stdout, _stderr, code)) => {
                if !stdout.trim().is_empty() {
                    text.push_str(&format!("agent (exit {code}):\n{}\n", stdout.trim()));
                }
            }
            Err(output) => {
                text.push_str(&format!("agent failed: {}\n", output.stderr.trim()));
            }
        }
    }
    text.push_str(&format!(
        "stop: {} ({})\n",
        stop.describe(),
        stop.exit_code()
    ));
    if args.json {
        let value = loop_json(&options, &iterations, &stop);
        return Output {
            stdout: format!(
                "{}\n",
                serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
            ),
            stderr: String::new(),
            code: stop.exit_code(),
        };
    }
    if stop.exit_code() != 0 {
        Output {
            stdout: text,
            stderr: format!("tipple: {}\n", stop.describe()),
            code: stop.exit_code(),
        }
    } else {
        Output::ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_tools::test_selection::TestTarget;

    #[test]
    fn build_loop_prompt_lists_gaps_and_target() {
        let gaps = vec![
            UncoveredGap {
                file: "src/a.rs".to_string(),
                percent: 61.34,
                ranges: "12-18, 44".to_string(),
            },
            UncoveredGap {
                file: "src/b.rs".to_string(),
                percent: 80.0,
                ranges: "91".to_string(),
            },
        ];
        let prompt = build_loop_prompt(&gaps, Some(85.0));
        assert!(prompt.starts_with("Close the coverage gaps"));
        assert!(prompt.contains("Goal: raise overall line coverage to at least 85.0%."));
        assert!(prompt.contains("- src/a.rs: 61.3% covered, uncovered lines: 12-18, 44"));
        assert!(prompt.contains("- src/b.rs: 80.0% covered, uncovered lines: 91"));
        assert!(prompt.contains("Do not modify production source files"));
    }

    #[test]
    fn build_loop_prompt_handles_empty_gaps_without_target() {
        let prompt = build_loop_prompt(&[], None);
        assert!(!prompt.contains("Goal:"));
        assert!(prompt.contains("- none reported"));
    }

    #[test]
    fn loop_json_reports_stop_and_exit_code() {
        let options = LoopOptions {
            target: 80.0,
            max_iterations: 4,
            min_delta: 0.1,
            changed_files: vec!["src/a.rs".to_string()],
        };
        let iterations = vec![json!({ "percent": 72.5 })];
        let reached = loop_json(
            &options,
            &iterations,
            &LoopStop::TargetReached { percent: 80.0 },
        );
        assert_eq!(reached["target"], 80.0);
        assert_eq!(reached["max_iterations"], 4);
        assert_eq!(reached["changed_files"][0], "src/a.rs");
        assert_eq!(reached["iterations"][0]["percent"], 72.5);
        assert_eq!(reached["stop"], "coverage 80.0% reached the target");
        assert_eq!(reached["ok"], true);

        let failed = loop_json(&options, &iterations, &LoopStop::TestsFailed);
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["stop"], "tests failed; stopping the coverage loop");
    }

    #[test]
    fn selection_json_includes_target_kinds_and_reasons() {
        let selection = TestSelection {
            targets: vec![
                TestTarget {
                    kind: TargetKind::Cargo {
                        package: "tipple-cli".to_string(),
                        test: Some("perf_cli".to_string()),
                    },
                    reason: "direct test".to_string(),
                },
                TestTarget {
                    kind: TargetKind::File {
                        path: "part/cli/src/lib.rs".to_string(),
                    },
                    reason: "changed file".to_string(),
                },
            ],
            fallback: false,
            changed: vec!["part/cli/src/lib.rs".to_string()],
            ignored: vec!["README.md".to_string()],
        };
        let value = selection_json(&selection);
        assert_eq!(value["changed"][0], "part/cli/src/lib.rs");
        assert_eq!(value["ignored"][0], "README.md");
        assert_eq!(value["fallback"], false);
        assert_eq!(
            value["targets"][0]["label"],
            "cargo test -p tipple-cli --test perf_cli"
        );
        assert_eq!(value["targets"][0]["reason"], "direct test");
        assert_eq!(value["targets"][0]["kind"]["kind"], "cargo");
        assert_eq!(value["targets"][0]["kind"]["package"], "tipple-cli");
        assert_eq!(value["targets"][0]["kind"]["test"], "perf_cli");
        assert_eq!(value["targets"][1]["label"], "part/cli/src/lib.rs");
        assert_eq!(value["targets"][1]["kind"]["kind"], "file");
        assert_eq!(value["targets"][1]["kind"]["path"], "part/cli/src/lib.rs");
    }
}
