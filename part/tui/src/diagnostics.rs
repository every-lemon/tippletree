#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiagnosticsSummary {
    pub errors: usize,
    pub warnings: usize,
}

impl DiagnosticsSummary {
    pub fn clean(&self) -> bool {
        self.errors == 0 && self.warnings == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticLineKind {
    Error,
    Warning,
    Plain,
}

pub fn classify_line(line: &str) -> DiagnosticLineKind {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with("$ ") {
        return DiagnosticLineKind::Plain;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("error")
        || lower.contains(": error")
        || lower.contains("error[")
        || lower.contains("error:")
        || lower.starts_with("fatal")
    {
        DiagnosticLineKind::Error
    } else if lower.starts_with("warning")
        || lower.contains(": warning")
        || lower.contains("warning:")
    {
        DiagnosticLineKind::Warning
    } else {
        DiagnosticLineKind::Plain
    }
}

pub fn summarize(output: &str) -> DiagnosticsSummary {
    let mut summary = DiagnosticsSummary::default();
    for line in output.lines() {
        match classify_line(line) {
            DiagnosticLineKind::Error => summary.errors += 1,
            DiagnosticLineKind::Warning => summary.warnings += 1,
            DiagnosticLineKind::Plain => {}
        }
    }
    summary
}

pub fn plural(count: usize, word: &str) -> String {
    if count == 1 {
        format!("1 {word}")
    } else {
        format!("{count} {word}s")
    }
}

pub fn card_counts(summary: &DiagnosticsSummary) -> String {
    let mut parts = Vec::new();
    if summary.errors > 0 {
        parts.push(plural(summary.errors, "error"));
    }
    if summary.warnings > 0 {
        parts.push(plural(summary.warnings, "warning"));
    }
    if parts.is_empty() {
        "clean".to_string()
    } else {
        parts.join(" · ")
    }
}

pub fn status_marker(summary: &DiagnosticsSummary) -> String {
    match (summary.errors, summary.warnings) {
        (0, 0) => "diagnostics ✓".to_string(),
        (errors, 0) => format!("⚠ {} err", errors),
        (0, warnings) => format!("⚠ {} warn", warnings),
        (errors, warnings) => format!("⚠ {} err · {} warn", errors, warnings),
    }
}

pub fn compact_lines(output: &str, limit: usize) -> Vec<String> {
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with("$ "))
        .collect();
    if limit == 0 {
        return Vec::new();
    }
    let mut flagged: Vec<String> = lines
        .iter()
        .filter(|line| classify_line(line) != DiagnosticLineKind::Plain)
        .map(|line| (*line).to_string())
        .collect();
    if flagged.len() >= limit {
        flagged.truncate(limit);
        return flagged;
    }
    for line in lines {
        if !flagged.iter().any(|existing| existing == line) {
            flagged.push(line.to_string());
        }
        if flagged.len() >= limit {
            break;
        }
    }
    flagged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_error_and_warning_lines() {
        let output = "$ cargo check (failed)\nsrc/lib.rs:1: error[E0425]: cannot find value\nsrc/lib.rs:4: warning: unused variable\nwarning: unused import\nerror: aborting due to 1 previous error";
        let summary = summarize(output);
        assert_eq!(summary.errors, 2);
        assert_eq!(summary.warnings, 2);
        assert!(!summary.clean());
        assert_eq!(card_counts(&summary), "2 errors · 2 warnings");
        assert_eq!(status_marker(&summary), "⚠ 2 err · 2 warn");
    }

    #[test]
    fn clean_output_reports_clean_labels() {
        let summary = summarize("ok\nno diagnostics matched the changed files");
        assert!(summary.clean());
        assert_eq!(card_counts(&summary), "clean");
        assert_eq!(status_marker(&summary), "diagnostics ✓");
    }

    #[test]
    fn singular_and_plural_counts_read_well() {
        assert_eq!(plural(1, "error"), "1 error");
        assert_eq!(plural(2, "error"), "2 errors");
        let summary = DiagnosticsSummary {
            errors: 0,
            warnings: 3,
        };
        assert_eq!(card_counts(&summary), "3 warnings");
        assert_eq!(status_marker(&summary), "⚠ 3 warn");
    }

    #[test]
    fn compact_lines_prioritize_flagged_lines() {
        let output = "$ cargo check (failed)\n   Compiling app v0.1\nsrc/main.rs:2: error: bad\nsrc/main.rs:9: warning: unused\nFinished dev\n";
        let compact = compact_lines(output, 2);
        assert_eq!(compact.len(), 2);
        assert!(compact[0].contains("error"));
        assert!(compact[1].contains("warning"));
        let compact = compact_lines(output, 10);
        assert!(compact.len() <= 5);
        assert!(compact.iter().all(|line| !line.starts_with("$ ")));
        assert!(compact_lines(output, 0).is_empty());
        assert_eq!(
            classify_line("src/lib.rs:1: error[E0425]"),
            DiagnosticLineKind::Error
        );
        assert_eq!(
            classify_line("note: this is plain"),
            DiagnosticLineKind::Plain
        );
    }
}
