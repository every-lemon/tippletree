use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::issues::{
    assign_issue, comment_issue, get_issue, label_issue, list_issues, IssueDetail, IssueSummary,
    IssueTrackerOptions,
};
use tipple_config::{TriageConfig, TriageRuleConfig};

const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "have", "has", "are", "was", "were",
    "not", "but", "when", "what", "which", "into", "after", "before", "then", "than", "its", "you",
    "your", "can", "could", "should", "would", "does", "did", "they", "them", "their", "there",
    "here", "also", "been", "being", "will", "all", "any", "some", "more", "most", "very", "just",
    "like", "over", "under", "about", "only", "other", "such", "same", "too", "via", "per",
    "while", "without", "within", "between", "using", "used", "use",
];

const MAX_DUPLICATES: usize = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DuplicateMatch {
    pub id: String,
    pub number: Option<u64>,
    pub title: String,
    pub url: Option<String>,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriageDecision {
    pub issue: IssueSummary,
    pub labels: Vec<String>,
    pub assignee: Option<String>,
    pub duplicates: Vec<DuplicateMatch>,
    pub plan: String,
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriageReport {
    pub applied: bool,
    pub decisions: Vec<TriageDecision>,
}

fn stem(word: &str) -> String {
    if word.len() > 4 && word.ends_with("es") {
        let prefix = &word[..word.len() - 2];
        if prefix.ends_with('s')
            || prefix.ends_with('x')
            || prefix.ends_with('z')
            || prefix.ends_with("ch")
            || prefix.ends_with("sh")
        {
            return prefix.to_string();
        }
    }
    if word.len() > 4 && word.ends_with('s') && !word.ends_with("ss") {
        word[..word.len() - 1].to_string()
    } else {
        word.to_string()
    }
}

pub fn tokenize(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(|word| word.to_ascii_lowercase())
        .filter(|word| word.len() >= 3 && !STOP_WORDS.contains(&word.as_str()))
        .map(|word| stem(&word))
        .collect()
}

fn normalize_title(title: &str) -> String {
    title
        .to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn weighted_tokens(title: &str, body: &str) -> BTreeMap<String, f64> {
    let mut weights: BTreeMap<String, f64> = BTreeMap::new();
    for token in tokenize(body) {
        *weights.entry(token).or_insert(0.0) += 1.0;
    }
    for token in tokenize(title) {
        *weights.entry(token).or_insert(0.0) += 2.0;
    }
    weights
}

pub fn duplicate_score(a_title: &str, a_body: &str, b_title: &str, b_body: &str) -> f64 {
    let normalized_a = normalize_title(a_title);
    let normalized_b = normalize_title(b_title);
    if !normalized_a.is_empty() && normalized_a == normalized_b {
        return 1.0;
    }
    let a = weighted_tokens(a_title, a_body);
    let b = weighted_tokens(b_title, b_body);
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut intersection = 0.0;
    let mut union = 0.0;
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    for key in keys {
        let wa = a.get(key).copied().unwrap_or(0.0);
        let wb = b.get(key).copied().unwrap_or(0.0);
        intersection += wa.min(wb);
        union += wa.max(wb);
    }
    if union <= 0.0 {
        0.0
    } else {
        intersection / union
    }
}

struct RuleMatch {
    labels: Vec<String>,
    paths: Vec<String>,
    assignee: Option<String>,
}

fn rule_matches(rule: &TriageRuleConfig, haystack: &str) -> bool {
    let mut matched = false;
    for keyword in &rule.keywords {
        let keyword = keyword.trim().to_ascii_lowercase();
        if !keyword.is_empty() && haystack.contains(&keyword) {
            matched = true;
            break;
        }
    }
    if !matched {
        for path in &rule.paths {
            let path = path.trim().to_ascii_lowercase();
            if !path.is_empty() && haystack.contains(&path) {
                matched = true;
                break;
            }
        }
    }
    matched
}

fn matched_rules(issue: &IssueSummary, body: &str, rules: &[TriageRuleConfig]) -> RuleMatch {
    let haystack = format!("{}\n{}", issue.title, body).to_ascii_lowercase();
    let existing: BTreeSet<String> = issue
        .labels
        .iter()
        .map(|label| label.to_ascii_lowercase())
        .collect();
    let mut labels: Vec<String> = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    let mut assignee: Option<String> = None;
    for rule in rules {
        if !rule_matches(rule, &haystack) {
            continue;
        }
        let label = rule.label.trim().to_string();
        if !label.is_empty()
            && !existing.contains(&label.to_ascii_lowercase())
            && !labels
                .iter()
                .any(|current| current.eq_ignore_ascii_case(&label))
        {
            labels.push(label);
        }
        for path in &rule.paths {
            let path = path.trim();
            if !path.is_empty() && haystack.contains(&path.to_ascii_lowercase()) {
                let path = path.to_string();
                if !paths
                    .iter()
                    .any(|current| current.eq_ignore_ascii_case(&path))
                {
                    paths.push(path);
                }
            }
        }
        if assignee.is_none() {
            if let Some(name) = &rule.assignee {
                let name = name.trim().trim_start_matches('@');
                if !name.is_empty() {
                    assignee = Some(name.to_string());
                }
            }
        }
    }
    RuleMatch {
        labels,
        paths,
        assignee,
    }
}

pub fn classify_labels(
    issue: &IssueSummary,
    body: &str,
    rules: &[TriageRuleConfig],
) -> Vec<String> {
    matched_rules(issue, body, rules).labels
}

pub fn choose_assignee(
    issue: &IssueSummary,
    rule_assignee: Option<&str>,
    pool: &[String],
    open: &[IssueSummary],
) -> Option<String> {
    if !issue.assignees.is_empty() {
        return None;
    }
    if let Some(name) = rule_assignee {
        let name = name.trim().trim_start_matches('@');
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    let candidates: Vec<String> = pool
        .iter()
        .map(|name| name.trim().trim_start_matches('@').to_string())
        .filter(|name| !name.is_empty())
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let mut best: Option<(String, usize)> = None;
    for candidate in candidates {
        let load = open
            .iter()
            .filter(|item| {
                item.assignees
                    .iter()
                    .any(|assignee| assignee.eq_ignore_ascii_case(&candidate))
            })
            .count();
        let replace = match &best {
            None => true,
            Some((_, best_load)) => load < *best_load,
        };
        if replace {
            best = Some((candidate, load));
        }
    }
    best.map(|(name, _)| name)
}

fn has_any_label(labels: &[String], needles: &[&str]) -> bool {
    labels.iter().any(|label| {
        let label = label.to_ascii_lowercase();
        needles.iter().any(|needle| label.contains(needle))
    })
}

pub fn build_plan(
    issue: &IssueSummary,
    labels: &[String],
    paths: &[String],
    assignee: Option<&str>,
    duplicates: &[DuplicateMatch],
) -> String {
    let identifier = issue
        .number
        .map(|number| format!("#{number}"))
        .unwrap_or_else(|| issue.id.clone());
    let mut plan = String::new();
    plan.push_str(&format!(
        "### Triage plan for {identifier}: {}\n\n",
        issue.title
    ));
    let all_labels: Vec<String> = issue
        .labels
        .iter()
        .cloned()
        .chain(labels.iter().cloned())
        .collect();
    if !all_labels.is_empty() {
        plan.push_str(&format!("- Labels: {}\n", all_labels.join(", ")));
    }
    let owner = issue
        .assignees
        .first()
        .cloned()
        .or_else(|| assignee.map(str::to_string));
    if let Some(owner) = owner {
        plan.push_str(&format!("- Assignee: {owner}\n"));
    } else {
        plan.push_str("- Assignee: unassigned\n");
    }
    if !duplicates.is_empty() {
        let listed: Vec<String> = duplicates
            .iter()
            .map(|duplicate| {
                let id = duplicate
                    .number
                    .map(|number| format!("#{number}"))
                    .unwrap_or_else(|| duplicate.id.clone());
                format!(
                    "{id} {} ({}%)",
                    duplicate.title,
                    (duplicate.score * 100.0).round()
                )
            })
            .collect();
        plan.push_str(&format!("- Possible duplicates: {}\n", listed.join(", ")));
    }
    plan.push_str("\n**Steps**\n\n");
    let bug = has_any_label(&all_labels, &["bug", "crash", "regression", "fix"]);
    let docs = has_any_label(&all_labels, &["docs", "documentation"]);
    let feature = has_any_label(&all_labels, &["enhancement", "feature"]);
    let question = has_any_label(&all_labels, &["question", "support"]);
    let mut steps: Vec<String> = Vec::new();
    if bug {
        steps.push("Reproduce the reported behavior and capture the failing input.".to_string());
    } else if feature {
        steps.push("Confirm the expected behavior and scope the change.".to_string());
    } else if docs {
        steps.push("Identify the pages and examples that need updating.".to_string());
    } else if question {
        steps.push("Answer the question and link any missing documentation.".to_string());
    } else {
        steps.push("Review the issue details and confirm the desired behavior.".to_string());
    }
    if !paths.is_empty() {
        steps.push(format!("Inspect the relevant code: {}.", paths.join(", ")));
    }
    if bug {
        steps.push("Add a regression test that fails before the fix.".to_string());
    } else {
        steps.push("Add or update tests covering the change.".to_string());
    }
    steps.push("Implement the change on a branch off `main`.".to_string());
    if let Some(first) = duplicates.first() {
        let id = first
            .number
            .map(|number| format!("#{number}"))
            .unwrap_or_else(|| first.id.clone());
        steps.push(format!(
            "Cross-link the duplicates or close as a duplicate of {id}."
        ));
    }
    steps.push("Open a PR that references this issue and update the changelog.".to_string());
    for (index, step) in steps.iter().enumerate() {
        plan.push_str(&format!("{}. {step}\n", index + 1));
    }
    plan.trim_end().to_string()
}

fn find_duplicates(
    target: &IssueDetail,
    candidates: &[IssueDetail],
    threshold: f64,
) -> Vec<DuplicateMatch> {
    let mut matches: Vec<DuplicateMatch> = candidates
        .iter()
        .filter(|candidate| candidate.issue.id != target.issue.id)
        .filter_map(|candidate| {
            let score = duplicate_score(
                &target.issue.title,
                &target.body,
                &candidate.issue.title,
                &candidate.body,
            );
            (score >= threshold).then(|| DuplicateMatch {
                id: candidate.issue.id.clone(),
                number: candidate.issue.number,
                title: candidate.issue.title.clone(),
                url: candidate.issue.url.clone(),
                score,
            })
        })
        .collect();
    matches.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });
    matches.truncate(MAX_DUPLICATES);
    matches
}

fn matches_id(issue: &IssueSummary, id: &str) -> bool {
    let id = id.trim().trim_start_matches('#');
    issue.id.eq_ignore_ascii_case(id)
        || issue
            .number
            .map(|number| number.to_string() == id)
            .unwrap_or(false)
}

pub async fn triage_issues(
    cwd: &Path,
    options: &IssueTrackerOptions,
    config: &TriageConfig,
    apply: bool,
    ids: &[String],
    limit: Option<usize>,
) -> Result<TriageReport, String> {
    let listed = list_issues(cwd, None, options).await?;
    let mut details: Vec<IssueDetail> = Vec::new();
    for issue in &listed {
        let detail = match get_issue(cwd, &issue.id, options).await {
            Ok(detail) => detail,
            Err(_) => IssueDetail {
                issue: issue.clone(),
                body: String::new(),
                comments: Vec::new(),
            },
        };
        details.push(detail);
    }
    let requested: Vec<String> = ids
        .iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    if !requested.is_empty() {
        for id in &requested {
            if details.iter().any(|detail| matches_id(&detail.issue, id)) {
                continue;
            }
            let detail = get_issue(cwd, id, options).await?;
            details.push(detail);
        }
    }
    let mut targets: Vec<IssueDetail> = if requested.is_empty() {
        details.clone()
    } else {
        details
            .iter()
            .filter(|detail| requested.iter().any(|id| matches_id(&detail.issue, id)))
            .cloned()
            .collect()
    };
    let max_issues = limit.unwrap_or(config.limit.max(1)).max(1);
    targets.truncate(max_issues);
    let threshold = if config.duplicate_threshold.is_finite() {
        config.duplicate_threshold.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let open: Vec<IssueSummary> = details.iter().map(|detail| detail.issue.clone()).collect();
    let mut decisions: Vec<TriageDecision> = Vec::new();
    for target in &targets {
        let matched = matched_rules(&target.issue, &target.body, &config.rules);
        let assignee = choose_assignee(
            &target.issue,
            matched.assignee.as_deref(),
            &config.assignees,
            &open,
        );
        let duplicates = find_duplicates(target, &details, threshold);
        let plan = build_plan(
            &target.issue,
            &matched.labels,
            &matched.paths,
            assignee.as_deref(),
            &duplicates,
        );
        let mut actions: Vec<String> = Vec::new();
        if apply {
            let id = target
                .issue
                .number
                .map(|number| number.to_string())
                .unwrap_or_else(|| target.issue.id.clone());
            if !matched.labels.is_empty() {
                match label_issue(cwd, &id, &matched.labels, options).await {
                    Ok(_) => actions.push(format!("labelled {}", matched.labels.join(", "))),
                    Err(error) => actions.push(format!("label failed: {error}")),
                }
            }
            if let Some(name) = &assignee {
                match assign_issue(cwd, &id, name, options).await {
                    Ok(_) => actions.push(format!("assigned {name}")),
                    Err(error) => actions.push(format!("assign failed: {error}")),
                }
            }
            if config.comment {
                match comment_issue(cwd, &id, &plan, options).await {
                    Ok(_) => actions.push("commented triage plan".to_string()),
                    Err(error) => actions.push(format!("comment failed: {error}")),
                }
            }
        }
        decisions.push(TriageDecision {
            issue: target.issue.clone(),
            labels: matched.labels,
            assignee,
            duplicates,
            plan,
            actions,
        });
    }
    Ok(TriageReport {
        applied: apply,
        decisions,
    })
}

pub fn format_triage_report(report: &TriageReport) -> String {
    let mode = if report.applied { "applied" } else { "dry run" };
    let mut out = format!("Triage ({mode}) — {} issue(s)\n", report.decisions.len());
    if report.decisions.is_empty() {
        out.push_str("No open issues to triage.\n");
        return out;
    }
    for decision in &report.decisions {
        let identifier = decision
            .issue
            .number
            .map(|number| format!("#{number}"))
            .unwrap_or_else(|| decision.issue.id.clone());
        out.push_str(&format!("\n{identifier} {}\n", decision.issue.title));
        if !decision.labels.is_empty() {
            out.push_str(&format!("  labels: {}\n", decision.labels.join(", ")));
        }
        if let Some(assignee) = &decision.assignee {
            out.push_str(&format!("  assignee: {assignee}\n"));
        }
        if !decision.duplicates.is_empty() {
            let listed: Vec<String> = decision
                .duplicates
                .iter()
                .map(|duplicate| {
                    let id = duplicate
                        .number
                        .map(|number| format!("#{number}"))
                        .unwrap_or_else(|| duplicate.id.clone());
                    format!(
                        "{id} {} ({}%)",
                        duplicate.title,
                        (duplicate.score * 100.0).round()
                    )
                })
                .collect();
            out.push_str(&format!("  duplicates: {}\n", listed.join(", ")));
        }
        if !decision.actions.is_empty() {
            out.push_str(&format!("  actions: {}\n", decision.actions.join("; ")));
        }
        out.push_str("  plan:\n");
        for line in decision.plan.lines() {
            out.push_str(&format!("    {line}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    fn summary(
        id: &str,
        number: u64,
        title: &str,
        labels: &[&str],
        assignees: &[&str],
    ) -> IssueSummary {
        IssueSummary {
            id: id.to_string(),
            number: Some(number),
            title: title.to_string(),
            state: "open".to_string(),
            author: None,
            labels: labels.iter().map(|label| label.to_string()).collect(),
            assignees: assignees.iter().map(|name| name.to_string()).collect(),
            url: None,
            updated_at: None,
            provider: "github".to_string(),
        }
    }

    fn rule(
        label: &str,
        keywords: &[&str],
        paths: &[&str],
        assignee: Option<&str>,
    ) -> TriageRuleConfig {
        TriageRuleConfig {
            label: label.to_string(),
            keywords: keywords.iter().map(|item| item.to_string()).collect(),
            paths: paths.iter().map(|item| item.to_string()).collect(),
            assignee: assignee.map(str::to_string),
        }
    }

    #[test]
    fn tokenize_strips_stop_words_and_plurals() {
        let tokens = tokenize("The parser crashes with empty inputs and tokens");
        assert!(tokens.contains("parser"));
        assert!(tokens.contains("crash"));
        assert!(tokens.contains("empty"));
        assert!(tokens.contains("input"));
        assert!(tokens.contains("token"));
        assert!(!tokens.contains("the"));
        assert!(!tokens.contains("with"));
    }

    #[test]
    fn duplicate_score_ranks_similar_issues() {
        let exact = duplicate_score(
            "Parser crashes on empty input",
            "Crashes when input is empty",
            "Parser crashes on empty input",
            "Same crash",
        );
        assert!((exact - 1.0).abs() < f64::EPSILON);
        let similar = duplicate_score(
            "Parser crashes on empty input",
            "Parser crashes when the input is empty",
            "Parser crash on empty input",
            "Parser crashes with an empty input value",
        );
        assert!(similar > 0.5, "score {similar}");
        let unrelated = duplicate_score(
            "Parser crashes on empty input",
            "Parser crashes when the input is empty",
            "Theme colours in the status bar",
            "The light theme renders unreadable text",
        );
        assert!(unrelated < 0.2, "score {unrelated}");
    }

    #[test]
    fn classify_labels_matches_keywords_and_paths() {
        let issue = summary("12", 12, "Parser crashes", &["bug"], &[]);
        let rules = vec![
            rule("bug", &["crash"], &[], None),
            rule("area:parser", &[], &["src/parser.rs"], Some("alice")),
            rule("docs", &["documentation"], &[], None),
        ];
        let matched = matched_rules(&issue, "Fails in src/parser.rs on empty input", &rules);
        assert_eq!(matched.labels, vec!["area:parser".to_string()]);
        assert_eq!(matched.paths, vec!["src/parser.rs".to_string()]);
        assert_eq!(matched.assignee.as_deref(), Some("alice"));
    }

    #[test]
    fn choose_assignee_prefers_rules_then_least_loaded() {
        let pool = vec!["bob".to_string(), "alice".to_string(), "carol".to_string()];
        let open = vec![
            summary("1", 1, "One", &[], &["bob", "alice"]),
            summary("2", 2, "Two", &[], &["bob"]),
        ];
        let issue = summary("3", 3, "Three", &[], &[]);
        assert_eq!(
            choose_assignee(&issue, None, &pool, &open).as_deref(),
            Some("carol")
        );
        assert_eq!(
            choose_assignee(&issue, Some("@dave"), &pool, &open).as_deref(),
            Some("dave")
        );
        let assigned = summary("4", 4, "Four", &[], &["bob"]);
        assert_eq!(choose_assignee(&assigned, None, &pool, &open), None);
    }

    #[test]
    fn build_plan_covers_labels_paths_and_duplicates() {
        let issue = summary("12", 12, "Parser crashes", &[], &[]);
        let duplicates = vec![DuplicateMatch {
            id: "7".to_string(),
            number: Some(7),
            title: "Parser crash".to_string(),
            url: None,
            score: 0.75,
        }];
        let plan = build_plan(
            &issue,
            &["bug".to_string()],
            &["src/parser.rs".to_string()],
            Some("alice"),
            &duplicates,
        );
        assert!(plan.contains("### Triage plan for #12: Parser crashes"));
        assert!(plan.contains("- Labels: bug"));
        assert!(plan.contains("- Assignee: alice"));
        assert!(plan.contains("#7 Parser crash (75%)"));
        assert!(plan.contains("Reproduce the reported behavior"));
        assert!(plan.contains("src/parser.rs"));
        assert!(plan.contains("duplicate of #7"));
    }

    struct Fixture {
        root: PathBuf,
        repo: PathBuf,
        log: PathBuf,
        comments: PathBuf,
        fixtures: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let root =
                std::env::temp_dir().join(format!("tipple-triage-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let repo = root.join("repo");
            let fixtures = root.join("fixtures");
            std::fs::create_dir_all(&repo).unwrap();
            std::fs::create_dir_all(&fixtures).unwrap();
            let log = root.join("gh.log");
            let comments = root.join("comments.log");
            let script = root.join("gh");
            std::fs::write(
                &script,
                "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$TIPPLETREE_GH_LOG\"\nif [ \"$1\" = \"auth\" ]; then exit 0; fi\nif [ \"$1\" = \"issue\" ] && [ \"$2\" = \"list\" ]; then cat \"$TIPPLETREE_TRIAGE_FIXTURES/list.json\"; exit 0; fi\nif [ \"$1\" = \"issue\" ] && [ \"$2\" = \"view\" ]; then cat \"$TIPPLETREE_TRIAGE_FIXTURES/view-$3.json\"; exit 0; fi\nif [ \"$1\" = \"issue\" ] && [ \"$2\" = \"comment\" ]; then shift 3; printf '%s\\n' \"$*\" >> \"$TIPPLETREE_TRIAGE_COMMENTS\"; exit 0; fi\nif [ \"$1\" = \"issue\" ] && [ \"$2\" = \"edit\" ]; then exit 0; fi\necho \"unsupported gh call: $*\" >&2; exit 1\n",
            )
            .unwrap();
            let status = Command::new("chmod")
                .arg("+x")
                .arg(&script)
                .status()
                .unwrap();
            assert!(status.success());
            std::fs::write(
                fixtures.join("list.json"),
                r#"[{"number":12,"title":"Parser crashes on empty input","state":"OPEN","author":{"login":"alice"},"labels":[],"assignees":[],"url":"https://github.com/acme/demo/issues/12","updatedAt":"2027-01-01T00:00:00Z"},{"number":7,"title":"Parser crash on empty input","state":"OPEN","author":{"login":"bob"},"labels":[{"name":"bug"}],"assignees":[{"login":"bob"}],"url":"https://github.com/acme/demo/issues/7","updatedAt":"2027-01-01T00:00:00Z"}]"#,
            )
            .unwrap();
            std::fs::write(
                fixtures.join("view-12.json"),
                r#"{"number":12,"title":"Parser crashes on empty input","body":"Crashes in src/parser.rs when the input is empty","state":"OPEN","author":{"login":"alice"},"labels":[],"assignees":[],"url":"https://github.com/acme/demo/issues/12","updatedAt":"2027-01-01T00:00:00Z","comments":[]}"#,
            )
            .unwrap();
            std::fs::write(
                fixtures.join("view-7.json"),
                r#"{"number":7,"title":"Parser crash on empty input","body":"Parser crashes on empty input in src/parser.rs","state":"OPEN","author":{"login":"bob"},"labels":[{"name":"bug"}],"assignees":[{"login":"bob"}],"url":"https://github.com/acme/demo/issues/7","updatedAt":"2027-01-01T00:00:00Z","comments":[]}"#,
            )
            .unwrap();
            Self {
                root,
                repo,
                log,
                comments,
                fixtures,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn triage_reports_and_applies_labels_assignee_and_plan() {
        let fixture = Fixture::new();
        let guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        std::env::set_var("TIPPLETREE_GH_BIN", fixture.root.join("gh"));
        std::env::set_var("TIPPLETREE_GH_LOG", &fixture.log);
        std::env::set_var("TIPPLETREE_TRIAGE_FIXTURES", &fixture.fixtures);
        std::env::set_var("TIPPLETREE_TRIAGE_COMMENTS", &fixture.comments);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let options = IssueTrackerOptions {
            provider: "github".to_string(),
            repo: Some("acme/demo".to_string()),
            ..IssueTrackerOptions::default()
        };
        let config = TriageConfig {
            rules: vec![rule("bug", &["crash"], &["src/parser.rs"], None)],
            assignees: vec!["alice".to_string(), "bob".to_string()],
            duplicate_threshold: 0.4,
            comment: true,
            limit: 10,
        };
        let report = rt
            .block_on(triage_issues(
                &fixture.repo,
                &options,
                &config,
                true,
                &[],
                None,
            ))
            .unwrap();
        assert!(report.applied);
        assert_eq!(report.decisions.len(), 2);
        let target = report
            .decisions
            .iter()
            .find(|decision| decision.issue.number == Some(12))
            .unwrap();
        assert_eq!(target.labels, vec!["bug".to_string()]);
        assert_eq!(target.assignee.as_deref(), Some("alice"));
        assert_eq!(target.duplicates.len(), 1);
        assert_eq!(target.duplicates[0].number, Some(7));
        assert!(target.plan.contains("src/parser.rs"));
        assert!(target
            .actions
            .iter()
            .any(|action| action.contains("labelled bug")));
        assert!(target
            .actions
            .iter()
            .any(|action| action.contains("assigned alice")));
        assert!(target
            .actions
            .iter()
            .any(|action| action == "commented triage plan"));
        let other = report
            .decisions
            .iter()
            .find(|decision| decision.issue.number == Some(7))
            .unwrap();
        assert_eq!(other.assignee, None);
        assert!(other.labels.is_empty());
        let rendered = format_triage_report(&report);
        assert!(rendered.contains("Triage (applied)"));
        assert!(rendered.contains("#12 Parser crashes on empty input"));
        let log = std::fs::read_to_string(&fixture.log).unwrap();
        assert!(log.contains("--add-label\nbug"));
        assert!(log.contains("--add-assignee\nalice"));
        let comments = std::fs::read_to_string(&fixture.comments).unwrap();
        assert!(comments.contains("Triage plan for #12"));
        drop(guard);
    }
}
