use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use tipple_tools::perf::{
    baseline_path, build_run, compare_runs, format_comparison, format_hot_functions,
    format_hot_symbols, format_run, list_baselines, load_baseline, parse_perf_report, rank_hot,
    run_workloads, save_baseline, PerfRun, DEFAULT_ITERATIONS, DEFAULT_THRESHOLD_PCT,
};

use crate::{Output, PerfAction, PerfArgs};

pub fn perf_dir() -> PathBuf {
    tipple_config::paths().state_dir.join("perf")
}

pub fn perf_command(args: PerfArgs) -> Output {
    match args.action.unwrap_or(PerfAction::Run {
        iterations: DEFAULT_ITERATIONS,
        filter: None,
        baseline: "main".to_string(),
        save_baseline: None,
        threshold: DEFAULT_THRESHOLD_PCT,
        json: false,
    }) {
        PerfAction::Run {
            iterations,
            filter,
            baseline,
            save_baseline,
            threshold,
            json,
        } => run_command(
            iterations,
            filter.as_deref(),
            &baseline,
            save_baseline.as_deref(),
            threshold,
            json,
        ),
        PerfAction::Sample {
            iterations,
            top,
            json,
            command,
        } => sample_command(iterations, top, json, command),
        PerfAction::List { json } => list_command(json),
    }
}

fn run_command(
    iterations: u32,
    filter: Option<&str>,
    baseline: &str,
    save_label: Option<&str>,
    threshold: f64,
    json: bool,
) -> Output {
    if !threshold.is_finite() || threshold < 0.0 {
        return Output::usage("tipple perf: --threshold must be a non-negative number".to_string());
    }
    let label = save_label.unwrap_or("current");
    let run = build_run(label, iterations, filter);
    if run.samples.is_empty() {
        return Output::error(format!(
            "tipple perf: no workload matches `{}`",
            filter.unwrap_or_default()
        ));
    }
    let dir = perf_dir();
    let baseline_run = if baseline_path(&dir, baseline).is_file() {
        match load_baseline(&dir, baseline) {
            Ok(run) => Some(run),
            Err(err) => return Output::error(format!("tipple perf: {err}")),
        }
    } else {
        None
    };
    let comparison = baseline_run
        .as_ref()
        .map(|base| compare_runs(base, &run, threshold));
    let saved = match save_label {
        Some(_) => match save_baseline(&dir, &run) {
            Ok(path) => Some(path),
            Err(err) => return Output::error(format!("tipple perf: {err}")),
        },
        None => None,
    };
    let failed = comparison
        .as_ref()
        .map(|comparison| !comparison.passed())
        .unwrap_or(false);
    if json {
        let payload = serde_json::json!({
            "run": run,
            "baseline": baseline,
            "comparison": comparison,
            "saved": saved.as_ref().map(|path| path.display().to_string()),
            "passed": !failed,
        });
        let stdout = format!(
            "{}\n",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
        let stderr = if failed {
            regression_message(&comparison)
        } else {
            String::new()
        };
        return Output {
            stdout,
            stderr,
            code: if failed { 1 } else { 0 },
        };
    }
    let mut stdout = format_run(&run);
    stdout.push('\n');
    match &comparison {
        Some(comparison) => stdout.push_str(&format_comparison(comparison)),
        None => stdout.push_str(&format!(
            "no stored baseline `{baseline}`; record one with --save-baseline {baseline}\n"
        )),
    }
    if let Some(path) = &saved {
        stdout.push_str(&format!("saved baseline: {}\n", path.display()));
    }
    let stderr = if failed {
        regression_message(&comparison)
    } else {
        String::new()
    };
    Output {
        stdout,
        stderr,
        code: if failed { 1 } else { 0 },
    }
}

fn regression_message(comparison: &Option<tipple_tools::perf::PerfComparison>) -> String {
    match comparison {
        Some(comparison) => format!(
            "tipple perf: {} regression(s) above {}%: {}\n",
            comparison.regressions,
            comparison.threshold_pct,
            comparison.regressed_names().join(", ")
        ),
        None => String::new(),
    }
}

fn perf_binary_available() -> bool {
    Command::new("perf")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn try_perf_record(command: &[String]) -> Result<String, String> {
    if !perf_binary_available() {
        return Err("perf not found on PATH".to_string());
    }
    let data = std::env::temp_dir().join(format!(
        "tipple-perf-{}-{}.data",
        std::process::id(),
        tipple_tools::perf::now_ms()
    ));
    let recorded = Command::new("perf")
        .args(["record", "-F", "99", "-g", "-o"])
        .arg(&data)
        .arg("--")
        .args(command)
        .output();
    let outcome = match recorded {
        Ok(output) if output.status.success() && data.is_file() => {
            match Command::new("perf")
                .args([
                    "report",
                    "--stdio",
                    "--no-children",
                    "--percent-limit",
                    "0.1",
                    "-i",
                ])
                .arg(&data)
                .output()
            {
                Ok(report) if report.status.success() => {
                    Ok(String::from_utf8_lossy(&report.stdout).into_owned())
                }
                Ok(report) => Err(format!(
                    "perf report exited with {}: {}",
                    report.status,
                    first_line(&report.stderr)
                )),
                Err(err) => Err(format!("perf report failed: {err}")),
            }
        }
        Ok(output) => Err(format!(
            "perf record exited with {}: {}",
            output.status,
            first_line(&output.stderr)
        )),
        Err(err) => Err(format!("perf record failed: {err}")),
    };
    let _ = std::fs::remove_file(&data);
    outcome
}

fn first_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .chars()
        .take(160)
        .collect()
}

fn sample_command(iterations: u32, top: usize, json: bool, command: Vec<String>) -> Output {
    let top = top.max(1);
    let mut fallback_reason: Option<String> = None;
    if !command.is_empty() {
        match try_perf_record(&command) {
            Ok(report) => {
                let symbols = parse_perf_report(&report, top);
                if !symbols.is_empty() {
                    if json {
                        let payload = serde_json::json!({
                            "mode": "perf",
                            "command": command.join(" "),
                            "hot": symbols,
                        });
                        return Output::ok(format!(
                            "{}\n",
                            serde_json::to_string_pretty(&payload).unwrap_or_default()
                        ));
                    }
                    let mut text = format!("perf profile of `{}`:\n", command.join(" "));
                    text.push_str(&format_hot_symbols(&symbols));
                    return Output::ok(text);
                }
                fallback_reason = Some("perf report named no symbols".to_string());
            }
            Err(reason) => fallback_reason = Some(reason),
        }
    }
    timing_wrapper(iterations, top, json, &command, fallback_reason)
}

fn timing_wrapper(
    iterations: u32,
    top: usize,
    json: bool,
    command: &[String],
    fallback_reason: Option<String>,
) -> Output {
    let mut command_note = String::new();
    let mut command_record = serde_json::Value::Null;
    if !command.is_empty() {
        let started = Instant::now();
        let outcome = if json {
            Command::new(&command[0])
                .args(&command[1..])
                .output()
                .map(|output| output.status)
        } else {
            Command::new(&command[0]).args(&command[1..]).status()
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match outcome {
            Ok(status) => {
                command_note = format!(
                    "command `{}` finished in {elapsed_ms} ms ({status})\n",
                    command.join(" ")
                );
                command_record = serde_json::json!({
                    "command": command.join(" "),
                    "elapsed_ms": elapsed_ms,
                    "success": status.success(),
                    "exit_code": status.code(),
                });
            }
            Err(err) => {
                return Output::error(format!(
                    "tipple perf: cannot run `{}`: {err}",
                    command.join(" ")
                ));
            }
        }
    }
    let samples = run_workloads(iterations, None);
    let hot = rank_hot(&samples, top);
    if json {
        let payload = serde_json::json!({
            "mode": "timing-wrapper",
            "fallback_reason": fallback_reason,
            "command": command_record,
            "hot": hot,
        });
        return Output::ok(format!(
            "{}\n",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        ));
    }
    let mut text = String::new();
    if let Some(reason) = &fallback_reason {
        text.push_str(&format!(
            "perf unavailable ({reason}); falling back to the timing wrapper\n"
        ));
    }
    text.push_str(&command_note);
    text.push_str("hottest functions (timing wrapper):\n");
    text.push_str(&format_hot_functions(&hot));
    Output::ok(text)
}

fn list_command(json: bool) -> Output {
    let dir = perf_dir();
    let labels = list_baselines(&dir);
    let mut runs: Vec<PerfRun> = Vec::new();
    for label in &labels {
        if let Ok(run) = load_baseline(&dir, label) {
            runs.push(run);
        }
    }
    if json {
        let items: Vec<serde_json::Value> = runs
            .iter()
            .map(|run| {
                serde_json::json!({
                    "label": run.label,
                    "iterations": run.iterations,
                    "recorded_at_ms": run.recorded_at_ms,
                    "workloads": run.samples.len(),
                })
            })
            .collect();
        return Output::ok(format!(
            "{}\n",
            serde_json::to_string_pretty(&items).unwrap_or_default()
        ));
    }
    if runs.is_empty() {
        return Output::ok(format!("no baselines in {}\n", dir.display()));
    }
    let mut text = format!("{} baseline(s) in {}:\n", runs.len(), dir.display());
    for run in &runs {
        text.push_str(&format!(
            "{:<20} {:>10} iterations  {:>3} workloads\n",
            run.label,
            run.iterations,
            run.samples.len()
        ));
    }
    Output::ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_tools::perf::{ComparisonRow, Delta, PerfComparison};

    fn comparison(threshold_pct: f64, rows: Vec<ComparisonRow>) -> PerfComparison {
        let regressions = rows
            .iter()
            .filter(|row| row.status == Delta::Regressed)
            .count();
        let improvements = rows
            .iter()
            .filter(|row| row.status == Delta::Improved)
            .count();
        PerfComparison {
            baseline_label: "main".into(),
            current_label: "current".into(),
            threshold_pct,
            rows,
            regressions,
            improvements,
        }
    }

    fn row(name: &str, status: Delta) -> ComparisonRow {
        ComparisonRow {
            name: name.into(),
            baseline_ns_per_iter: Some(100.0),
            current_ns_per_iter: Some(120.0),
            delta_pct: Some(20.0),
            status,
        }
    }

    #[test]
    fn first_line_skips_blanks_trims_and_truncates() {
        assert_eq!(
            first_line(b"  \n\n  hello world  \nsecond\n"),
            "hello world"
        );
        assert_eq!(first_line(b""), "");
        assert_eq!(first_line(b"   \n\t\n"), "");
        assert_eq!(first_line(b"caf\xe9 ok"), "caf\u{fffd} ok");
        let long = format!("  {}  \n", "x".repeat(200));
        assert_eq!(first_line(long.as_bytes()).chars().count(), 160);
    }

    #[test]
    fn regression_message_is_empty_without_a_comparison() {
        assert_eq!(regression_message(&None), "");
    }

    #[test]
    fn regression_message_names_every_regressed_workload() {
        let comparison = Some(comparison(
            5.0,
            vec![
                row("select", Delta::Regressed),
                row("write", Delta::Improved),
                row("render", Delta::Regressed),
            ],
        ));
        assert_eq!(
            regression_message(&comparison),
            "tipple perf: 2 regression(s) above 5%: select, render\n"
        );
    }

    #[test]
    fn run_command_rejects_a_negative_or_non_finite_threshold() {
        for threshold in [-1.0, f64::NAN, f64::INFINITY] {
            let output = run_command(1, None, "main", None, threshold, false);
            assert_ne!(output.code, 0);
            assert!(
                output
                    .stderr
                    .contains("--threshold must be a non-negative number"),
                "unexpected stderr: {}",
                output.stderr
            );
            assert!(output.stdout.is_empty());
        }
    }

    #[test]
    fn run_command_reports_a_filter_that_matches_no_workload() {
        let output = run_command(1, Some("no-such-workload"), "main", None, 5.0, true);
        assert_ne!(output.code, 0);
        assert!(
            output
                .stderr
                .contains("no workload matches `no-such-workload`"),
            "unexpected stderr: {}",
            output.stderr
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(filter: Option<&str>, threshold: f64) -> Output {
        perf_command(PerfArgs {
            action: Some(PerfAction::Run {
                iterations: 1,
                filter: filter.map(str::to_string),
                baseline: "main".to_string(),
                save_baseline: None,
                threshold,
                json: false,
            }),
        })
    }

    #[test]
    fn run_rejects_negative_and_non_finite_thresholds() {
        for threshold in [-1.0, f64::NAN, f64::INFINITY] {
            let output = run(None, threshold);
            assert_eq!(output.code, 2);
            assert!(output.stdout.is_empty());
            assert!(
                output
                    .stderr
                    .contains("--threshold must be a non-negative number"),
                "{}",
                output.stderr
            );
        }
    }

    #[test]
    fn run_reports_an_unknown_filter_with_exit_one() {
        let output = run(Some("no-such-workload-name"), 10.0);
        assert_eq!(output.code, 1);
        assert!(output.stdout.is_empty());
        assert!(
            output
                .stderr
                .contains("no workload matches `no-such-workload-name`"),
            "{}",
            output.stderr
        );
    }

    #[test]
    fn list_reports_the_baseline_directory_in_text_and_json() {
        let text = perf_command(PerfArgs {
            action: Some(PerfAction::List { json: false }),
        });
        assert_eq!(text.code, 0);
        assert!(text.stderr.is_empty());
        assert!(
            text.stdout.contains("baseline")
                && text.stdout.contains(&perf_dir().display().to_string()),
            "{}",
            text.stdout
        );

        let json = perf_command(PerfArgs {
            action: Some(PerfAction::List { json: true }),
        });
        assert_eq!(json.code, 0);
        let parsed: serde_json::Value = serde_json::from_str(&json.stdout).expect("baseline list");
        assert!(parsed.is_array());
    }

    #[test]
    fn sample_without_a_command_uses_the_timing_wrapper() {
        let output = perf_command(PerfArgs {
            action: Some(PerfAction::Sample {
                iterations: 1,
                top: 1,
                json: false,
                command: Vec::new(),
            }),
        });
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(
            output
                .stdout
                .contains("hottest functions (timing wrapper):"),
            "{}",
            output.stdout
        );

        let json = perf_command(PerfArgs {
            action: Some(PerfAction::Sample {
                iterations: 1,
                top: 1,
                json: true,
                command: Vec::new(),
            }),
        });
        assert_eq!(json.code, 0);
        let parsed: serde_json::Value = serde_json::from_str(&json.stdout).expect("sample JSON");
        assert_eq!(parsed["mode"], "timing-wrapper");
        assert!(parsed["hot"].is_array());
    }

    #[test]
    fn sample_with_a_missing_command_exits_one() {
        let output = perf_command(PerfArgs {
            action: Some(PerfAction::Sample {
                iterations: 1,
                top: 1,
                json: false,
                command: vec!["tipple-definitely-not-a-binary".to_string()],
            }),
        });
        assert_eq!(output.code, 1);
        assert!(output.stdout.is_empty());
        assert!(
            output
                .stderr
                .contains("cannot run `tipple-definitely-not-a-binary`"),
            "{}",
            output.stderr
        );
    }
}
