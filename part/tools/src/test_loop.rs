use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::quality::{self, CoverageFile};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoopOptions {
    pub target: f64,
    pub max_iterations: usize,
    pub min_delta: f64,
    pub changed_files: Vec<String>,
}

impl Default for LoopOptions {
    fn default() -> Self {
        Self {
            target: 0.0,
            max_iterations: 3,
            min_delta: 0.1,
            changed_files: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UncoveredGap {
    pub file: String,
    pub percent: f64,
    pub ranges: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoopMeasurement {
    pub percent: f64,
    pub files: Vec<CoverageFile>,
    pub tests_failed: bool,
}

impl LoopMeasurement {
    pub fn from_summary(summary: &Value, tests_failed: bool) -> Self {
        let percent = summary
            .get("percent")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        Self {
            percent,
            files: quality::coverage_files(summary),
            tests_failed,
        }
    }

    pub fn edited_gaps(&self, changed_files: &[String]) -> Vec<UncoveredGap> {
        let mut gaps = Vec::new();
        for file in &self.files {
            if file.gaps.is_empty() {
                continue;
            }
            if !matches_changed(&file.file, changed_files) {
                continue;
            }
            gaps.push(UncoveredGap {
                file: file.file.clone(),
                percent: file.percent,
                ranges: quality::format_gap_ranges(&file.gaps),
            });
        }
        gaps.sort_by(|a, b| {
            a.percent
                .total_cmp(&b.percent)
                .then_with(|| a.file.cmp(&b.file))
        });
        gaps
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LoopStop {
    TargetReached { percent: f64 },
    NoProgress { percent: f64, previous: f64 },
    IterationLimit { percent: f64 },
    TestsFailed,
}

impl LoopStop {
    pub fn describe(&self) -> String {
        match self {
            LoopStop::TargetReached { percent } => {
                format!("coverage {percent:.1}% reached the target")
            }
            LoopStop::NoProgress { percent, previous } => {
                format!("coverage stopped improving ({previous:.1}% -> {percent:.1}%)")
            }
            LoopStop::IterationLimit { percent } => {
                format!("iteration limit reached at {percent:.1}% coverage")
            }
            LoopStop::TestsFailed => "tests failed; stopping the coverage loop".to_string(),
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self {
            LoopStop::TargetReached { .. } => 0,
            _ => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LoopStep {
    Continue,
    Stop(LoopStop),
}

pub fn next_step(
    iteration: usize,
    previous_percent: Option<f64>,
    measurement: &LoopMeasurement,
    options: &LoopOptions,
) -> LoopStep {
    if measurement.tests_failed {
        return LoopStep::Stop(LoopStop::TestsFailed);
    }
    if options.target > 0.0 && measurement.percent >= options.target {
        return LoopStep::Stop(LoopStop::TargetReached {
            percent: measurement.percent,
        });
    }
    if let Some(previous) = previous_percent {
        let min_delta = options.min_delta.max(0.0);
        if measurement.percent - previous < min_delta {
            return LoopStep::Stop(LoopStop::NoProgress {
                percent: measurement.percent,
                previous,
            });
        }
    }
    if iteration >= options.max_iterations.max(1) {
        return LoopStep::Stop(LoopStop::IterationLimit {
            percent: measurement.percent,
        });
    }
    LoopStep::Continue
}

fn normalize(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    trimmed
        .strip_prefix("./")
        .unwrap_or(trimmed.as_str())
        .to_string()
}

fn matches_changed(coverage_file: &str, changed_files: &[String]) -> bool {
    let coverage_file = normalize(coverage_file);
    changed_files.iter().any(|changed| {
        let changed = normalize(changed);
        if changed.is_empty() {
            return false;
        }
        coverage_file == changed
            || coverage_file.ends_with(&format!("/{changed}"))
            || changed.ends_with(&format!("/{coverage_file}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measurement(percent: f64, tests_failed: bool) -> LoopMeasurement {
        LoopMeasurement {
            percent,
            files: Vec::new(),
            tests_failed,
        }
    }

    fn options(target: f64, max_iterations: usize) -> LoopOptions {
        LoopOptions {
            target,
            max_iterations,
            min_delta: 0.1,
            changed_files: Vec::new(),
        }
    }

    #[test]
    fn stops_when_the_target_is_reached() {
        let step = next_step(1, None, &measurement(85.0, false), &options(80.0, 5));
        assert_eq!(
            step,
            LoopStep::Stop(LoopStop::TargetReached { percent: 85.0 })
        );
        assert_eq!(LoopStop::TargetReached { percent: 85.0 }.exit_code(), 0);
    }

    #[test]
    fn failing_tests_stop_before_the_target_check() {
        let step = next_step(1, None, &measurement(95.0, true), &options(80.0, 5));
        assert_eq!(step, LoopStep::Stop(LoopStop::TestsFailed));
        assert_eq!(LoopStop::TestsFailed.exit_code(), 1);
    }

    #[test]
    fn stops_when_coverage_stops_improving() {
        let step = next_step(2, Some(50.0), &measurement(50.05, false), &options(0.0, 5));
        assert_eq!(
            step,
            LoopStep::Stop(LoopStop::NoProgress {
                percent: 50.05,
                previous: 50.0
            })
        );
        let step = next_step(2, Some(50.0), &measurement(51.0, false), &options(0.0, 5));
        assert_eq!(step, LoopStep::Continue);
    }

    #[test]
    fn stops_at_the_iteration_limit() {
        let step = next_step(3, Some(40.0), &measurement(55.0, false), &options(0.0, 3));
        assert_eq!(
            step,
            LoopStep::Stop(LoopStop::IterationLimit { percent: 55.0 })
        );
        assert_eq!(LoopStop::IterationLimit { percent: 55.0 }.exit_code(), 1);
    }

    #[test]
    fn reports_only_gaps_in_edited_files() {
        let measurement = LoopMeasurement {
            percent: 50.0,
            tests_failed: false,
            files: vec![
                CoverageFile {
                    file: "src/edited.rs".to_string(),
                    percent: 40.0,
                    covered: 4,
                    total: 10,
                    gaps: vec![(2, 4), (9, 9)],
                },
                CoverageFile {
                    file: "src/other.rs".to_string(),
                    percent: 10.0,
                    covered: 1,
                    total: 10,
                    gaps: vec![(1, 9)],
                },
                CoverageFile {
                    file: "src/fully.rs".to_string(),
                    percent: 100.0,
                    covered: 5,
                    total: 5,
                    gaps: Vec::new(),
                },
            ],
        };
        let gaps =
            measurement.edited_gaps(&["src/edited.rs".to_string(), "src/fully.rs".to_string()]);
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0].file, "src/edited.rs");
        assert_eq!(gaps[0].ranges, "2-4, 9");
        assert_eq!(gaps[0].percent, 40.0);
    }
}
