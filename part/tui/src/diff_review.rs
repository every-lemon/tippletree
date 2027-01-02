use std::path::Path;

use tipple_tools::git_ops;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkVerdict {
    Pending,
    Accept,
    Revert,
}

impl HunkVerdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accept => "accept",
            Self::Revert => "revert",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewHunk {
    pub path: String,
    pub index: usize,
    pub header: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffReview {
    pub hunks: Vec<ReviewHunk>,
    pub selected: usize,
    pub verdicts: Vec<HunkVerdict>,
}

impl DiffReview {
    pub fn new(hunks: Vec<ReviewHunk>) -> Option<Self> {
        if hunks.is_empty() {
            return None;
        }
        let verdicts = vec![HunkVerdict::Pending; hunks.len()];
        Some(Self {
            hunks,
            selected: 0,
            verdicts,
        })
    }

    pub fn selected_hunk(&self) -> Option<&ReviewHunk> {
        self.hunks.get(self.selected)
    }

    pub fn verdict_for(&self, index: usize) -> HunkVerdict {
        self.verdicts
            .get(index)
            .copied()
            .unwrap_or(HunkVerdict::Pending)
    }

    pub fn move_next(&mut self) {
        if self.selected + 1 < self.hunks.len() {
            self.selected += 1;
        }
    }

    pub fn move_prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn set_verdict(&mut self, verdict: HunkVerdict) {
        if let Some(slot) = self.verdicts.get_mut(self.selected) {
            *slot = verdict;
        }
    }

    pub fn set_all(&mut self, verdict: HunkVerdict) {
        for slot in self.verdicts.iter_mut() {
            *slot = verdict;
        }
    }

    pub fn count(&self, verdict: HunkVerdict) -> usize {
        self.verdicts
            .iter()
            .filter(|value| **value == verdict)
            .count()
    }

    /// Reverts run from the highest hunk index down so earlier hunk numbers stay valid.
    pub fn revert_targets(&self) -> Vec<(String, usize)> {
        let mut targets: Vec<(String, usize)> = self
            .hunks
            .iter()
            .zip(self.verdicts.iter())
            .filter(|(_, verdict)| **verdict == HunkVerdict::Revert)
            .map(|(hunk, _)| (hunk.path.clone(), hunk.index))
            .collect();
        targets.sort_by(|left, right| left.0.cmp(&right.0).then(right.1.cmp(&left.1)));
        targets
    }
}

pub fn changed_paths(cwd: &Path) -> Vec<String> {
    git_ops::status(cwd)
        .map(|report| report.entries.into_iter().map(|entry| entry.path).collect())
        .unwrap_or_default()
}

pub fn collect_hunks(cwd: &Path, paths: &[String]) -> Vec<ReviewHunk> {
    let candidates: Vec<String> = if paths.is_empty() {
        changed_paths(cwd)
    } else {
        paths.to_vec()
    };
    let mut hunks = Vec::new();
    for path in candidates {
        let Ok(diff) = git_ops::diff_text(cwd, &path, false) else {
            continue;
        };
        for (index, hunk) in git_ops::parse_diff_hunks(&diff).into_iter().enumerate() {
            hunks.push(ReviewHunk {
                path: path.clone(),
                index,
                header: hunk.header,
                lines: hunk.lines,
            });
        }
    }
    hunks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_hunks() -> Vec<ReviewHunk> {
        vec![
            ReviewHunk {
                path: "src/lib.rs".to_string(),
                index: 0,
                header: "@@ -1,2 +1,2 @@".to_string(),
                lines: vec!["-old".to_string(), "+new".to_string()],
            },
            ReviewHunk {
                path: "src/lib.rs".to_string(),
                index: 1,
                header: "@@ -8,2 +8,2 @@".to_string(),
                lines: vec!["-a".to_string(), "+b".to_string()],
            },
            ReviewHunk {
                path: "README.md".to_string(),
                index: 0,
                header: "@@ -1,1 +1,1 @@".to_string(),
                lines: vec!["-docs".to_string(), "+docs2".to_string()],
            },
        ]
    }

    #[test]
    fn reviews_start_pending_and_step_through_hunks() {
        let mut review = DiffReview::new(sample_hunks()).unwrap();
        assert_eq!(review.selected, 0);
        assert_eq!(review.count(HunkVerdict::Pending), 3);
        review.move_next();
        assert_eq!(review.selected, 1);
        review.move_prev();
        review.move_prev();
        assert_eq!(review.selected, 0);
        review.set_all(HunkVerdict::Pending);
        for _ in 0..5 {
            review.move_next();
        }
        assert_eq!(review.selected, 2);
    }

    #[test]
    fn revert_targets_run_highest_hunk_first_per_file() {
        let mut review = DiffReview::new(sample_hunks()).unwrap();
        review.set_verdict(HunkVerdict::Revert);
        review.move_next();
        review.set_verdict(HunkVerdict::Revert);
        review.move_next();
        review.set_verdict(HunkVerdict::Accept);
        assert_eq!(review.count(HunkVerdict::Revert), 2);
        assert_eq!(review.count(HunkVerdict::Accept), 1);
        assert_eq!(
            review.revert_targets(),
            vec![("src/lib.rs".to_string(), 1), ("src/lib.rs".to_string(), 0)]
        );
    }

    #[test]
    fn empty_hunk_list_does_not_open_a_review() {
        assert!(DiffReview::new(Vec::new()).is_none());
    }
}
