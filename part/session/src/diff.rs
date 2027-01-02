use serde::{Deserialize, Serialize};
use serde_json::Value;
use tipple_provider::{Content, Role, TokenUsage};

use crate::store::SessionState;

const LCS_CELL_LIMIT: usize = 4_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffOp {
    Same,
    Changed,
    Removed,
    Added,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DiffOptions {
    #[serde(default)]
    pub include_thinking: bool,
    #[serde(default)]
    pub ignore_whitespace: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSide {
    pub id: String,
    pub title: Option<String>,
    pub model: String,
    pub cwd: String,
    pub messages: usize,
    pub steps: usize,
    pub turns: usize,
    pub usage: TokenUsage,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffEntry {
    pub op: DiffOp,
    pub left_index: Option<usize>,
    pub right_index: Option<usize>,
    pub role: String,
    pub kind: String,
    pub left: Option<String>,
    pub right: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptDiff {
    pub left: TranscriptSide,
    pub right: TranscriptSide,
    pub entries: Vec<DiffEntry>,
    pub same: usize,
    pub changed: usize,
    pub removed: usize,
    pub added: usize,
}

impl TranscriptDiff {
    pub fn identical(&self) -> bool {
        self.changed == 0 && self.removed == 0 && self.added == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    role: &'static str,
    kind: &'static str,
    text: String,
}

impl Step {
    fn key_matches(&self, other: &Step) -> bool {
        self.role == other.role && self.kind == other.kind
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Match(usize, usize),
    Delete(usize),
    Insert(usize),
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

fn normalize_text(text: &str, ignore_whitespace: bool) -> String {
    if ignore_whitespace {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        text.trim_end().to_string()
    }
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = String::from("{");
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                out.push_str(&canonical_json(&map[*key]));
            }
            out.push('}');
            out
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(","))
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn session_steps(state: &SessionState, options: &DiffOptions) -> Vec<Step> {
    let mut steps = Vec::new();
    for message in &state.messages {
        let role = role_label(message.role);
        for block in &message.content {
            match block {
                Content::Text { text } => {
                    if text.trim().is_empty() {
                        continue;
                    }
                    steps.push(Step {
                        role,
                        kind: "text",
                        text: normalize_text(text, options.ignore_whitespace),
                    });
                }
                Content::Thinking { thinking, .. } => {
                    if !options.include_thinking || thinking.trim().is_empty() {
                        continue;
                    }
                    steps.push(Step {
                        role,
                        kind: "thinking",
                        text: normalize_text(thinking, options.ignore_whitespace),
                    });
                }
                Content::ToolUse { name, input, .. } => {
                    steps.push(Step {
                        role,
                        kind: "tool_call",
                        text: format!("{} {}", name, canonical_json(input)),
                    });
                }
                Content::ToolResult {
                    content, is_error, ..
                } => {
                    let body = normalize_text(content, options.ignore_whitespace);
                    let text = if *is_error {
                        format!("error: {body}")
                    } else {
                        body
                    };
                    steps.push(Step {
                        role,
                        kind: "tool_result",
                        text,
                    });
                }
                Content::Image(image) => {
                    steps.push(Step {
                        role,
                        kind: "image",
                        text: image.media_type.clone(),
                    });
                }
            }
        }
    }
    steps
}

fn count_turns(state: &SessionState) -> usize {
    state
        .messages
        .iter()
        .filter(|message| {
            message.role == Role::User
                && message
                    .content
                    .iter()
                    .any(|block| !matches!(block, Content::ToolResult { .. }))
        })
        .count()
}

fn transcript_side(state: &SessionState, steps: usize) -> TranscriptSide {
    TranscriptSide {
        id: state.id.clone(),
        title: state.title.clone(),
        model: state.model.clone(),
        cwd: state.cwd.clone(),
        messages: state.messages.len(),
        steps,
        turns: count_turns(state),
        usage: state.usage.clone(),
        cost_usd: state.cost_usd,
    }
}

fn lcs_ops(left: &[Step], right: &[Step]) -> Vec<Align> {
    let rows = left.len();
    let columns = right.len();
    let width = columns + 1;
    let mut table = vec![0u32; (rows + 1) * width];
    for i in (0..rows).rev() {
        for j in (0..columns).rev() {
            let value = if left[i] == right[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
            table[i * width + j] = value;
        }
    }
    let mut ops = Vec::with_capacity(rows + columns);
    let (mut i, mut j) = (0, 0);
    while i < rows && j < columns {
        if left[i] == right[j] {
            ops.push(Align::Match(i, j));
            i += 1;
            j += 1;
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            ops.push(Align::Delete(i));
            i += 1;
        } else {
            ops.push(Align::Insert(j));
            j += 1;
        }
    }
    while i < rows {
        ops.push(Align::Delete(i));
        i += 1;
    }
    while j < columns {
        ops.push(Align::Insert(j));
        j += 1;
    }
    ops
}

fn fallback_ops(left: &[Step], right: &[Step]) -> Vec<Align> {
    let mut prefix = 0;
    while prefix < left.len() && prefix < right.len() && left[prefix] == right[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < left.len() - prefix
        && suffix < right.len() - prefix
        && left[left.len() - 1 - suffix] == right[right.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let mut ops = Vec::new();
    for index in 0..prefix {
        ops.push(Align::Match(index, index));
    }
    let left_middle = left.len() - prefix - suffix;
    let right_middle = right.len() - prefix - suffix;
    let paired = left_middle.min(right_middle);
    for offset in 0..paired {
        ops.push(Align::Delete(prefix + offset));
        ops.push(Align::Insert(prefix + offset));
    }
    for offset in paired..left_middle {
        ops.push(Align::Delete(prefix + offset));
    }
    for offset in paired..right_middle {
        ops.push(Align::Insert(prefix + offset));
    }
    for offset in 0..suffix {
        ops.push(Align::Match(
            left.len() - suffix + offset,
            right.len() - suffix + offset,
        ));
    }
    ops
}

fn same_entry(left_index: usize, right_index: usize, step: &Step) -> DiffEntry {
    DiffEntry {
        op: DiffOp::Same,
        left_index: Some(left_index),
        right_index: Some(right_index),
        role: step.role.to_string(),
        kind: step.kind.to_string(),
        left: Some(step.text.clone()),
        right: Some(step.text.clone()),
    }
}

fn changed_entry(left_index: usize, right_index: usize, left: &Step, right: &Step) -> DiffEntry {
    DiffEntry {
        op: DiffOp::Changed,
        left_index: Some(left_index),
        right_index: Some(right_index),
        role: left.role.to_string(),
        kind: left.kind.to_string(),
        left: Some(left.text.clone()),
        right: Some(right.text.clone()),
    }
}

fn removed_entry(left_index: usize, step: &Step) -> DiffEntry {
    DiffEntry {
        op: DiffOp::Removed,
        left_index: Some(left_index),
        right_index: None,
        role: step.role.to_string(),
        kind: step.kind.to_string(),
        left: Some(step.text.clone()),
        right: None,
    }
}

fn added_entry(right_index: usize, step: &Step) -> DiffEntry {
    DiffEntry {
        op: DiffOp::Added,
        left_index: None,
        right_index: Some(right_index),
        role: step.role.to_string(),
        kind: step.kind.to_string(),
        left: None,
        right: Some(step.text.clone()),
    }
}

fn pair_gap(deletes: &[usize], inserts: &[usize], left: &[Step], right: &[Step]) -> Vec<DiffEntry> {
    let mut used = vec![false; inserts.len()];
    let mut entries = Vec::new();
    for &left_index in deletes {
        let step = &left[left_index];
        let partner = inserts
            .iter()
            .enumerate()
            .find(|(position, &right_index)| {
                !used[*position] && step.key_matches(&right[right_index])
            })
            .map(|(position, &right_index)| (position, right_index));
        match partner {
            Some((position, right_index)) => {
                used[position] = true;
                entries.push(changed_entry(
                    left_index,
                    right_index,
                    step,
                    &right[right_index],
                ));
            }
            None => entries.push(removed_entry(left_index, step)),
        }
    }
    for (position, &right_index) in inserts.iter().enumerate() {
        if !used[position] {
            entries.push(added_entry(right_index, &right[right_index]));
        }
    }
    entries
}

fn align(left: &[Step], right: &[Step]) -> Vec<DiffEntry> {
    let ops = if left.len().saturating_mul(right.len()) > LCS_CELL_LIMIT {
        fallback_ops(left, right)
    } else {
        lcs_ops(left, right)
    };
    let mut entries = Vec::new();
    let mut index = 0;
    while index < ops.len() {
        match ops[index] {
            Align::Match(left_index, right_index) => {
                entries.push(same_entry(left_index, right_index, &left[left_index]));
                index += 1;
            }
            _ => {
                let mut deletes = Vec::new();
                let mut inserts = Vec::new();
                while index < ops.len() {
                    match ops[index] {
                        Align::Match(..) => break,
                        Align::Delete(left_index) => deletes.push(left_index),
                        Align::Insert(right_index) => inserts.push(right_index),
                    }
                    index += 1;
                }
                entries.extend(pair_gap(&deletes, &inserts, left, right));
            }
        }
    }
    entries
}

pub fn diff_transcripts(
    left: &SessionState,
    right: &SessionState,
    options: &DiffOptions,
) -> TranscriptDiff {
    let left_steps = session_steps(left, options);
    let right_steps = session_steps(right, options);
    let entries = align(&left_steps, &right_steps);
    let mut diff = TranscriptDiff {
        left: transcript_side(left, left_steps.len()),
        right: transcript_side(right, right_steps.len()),
        entries: Vec::new(),
        same: 0,
        changed: 0,
        removed: 0,
        added: 0,
    };
    for entry in &entries {
        match entry.op {
            DiffOp::Same => diff.same += 1,
            DiffOp::Changed => diff.changed += 1,
            DiffOp::Removed => diff.removed += 1,
            DiffOp::Added => diff.added += 1,
        }
    }
    diff.entries = entries;
    diff
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnDiff {
    pub op: DiffOp,
    pub left_turn: Option<usize>,
    pub right_turn: Option<usize>,
    pub left_prompt: Option<String>,
    pub right_prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TurnComparison {
    pub same: usize,
    pub changed: usize,
    pub removed: usize,
    pub added: usize,
    pub entries: Vec<TurnDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FileComparison {
    pub only_left: Vec<String>,
    pub only_right: Vec<String>,
    pub shared: Vec<String>,
}

struct TurnView {
    prompt: String,
    answer: String,
}

impl TurnView {
    fn key(&self) -> String {
        format!("{}\u{1f}{}", self.prompt, self.answer)
    }
}

fn turn_views(state: &SessionState) -> Vec<TurnView> {
    let mut turns: Vec<TurnView> = Vec::new();
    for message in &state.messages {
        if message.role == Role::User
            && message
                .content
                .iter()
                .any(|block| !matches!(block, Content::ToolResult { .. }))
        {
            turns.push(TurnView {
                prompt: message.text().trim().to_string(),
                answer: String::new(),
            });
            continue;
        }
        if message.role == Role::Assistant {
            let answer = message.text().trim().to_string();
            if let Some(turn) = turns.last_mut().filter(|_| !answer.is_empty()) {
                turn.answer = answer;
            }
        }
    }
    turns
}

fn turn_steps(turns: &[TurnView]) -> Vec<Step> {
    turns
        .iter()
        .map(|turn| Step {
            role: "turn",
            kind: "prompt",
            text: turn.key(),
        })
        .collect()
}

pub fn compare_turns(left: &SessionState, right: &SessionState) -> TurnComparison {
    let left_turns = turn_views(left);
    let right_turns = turn_views(right);
    let entries = align(&turn_steps(&left_turns), &turn_steps(&right_turns));
    let mut comparison = TurnComparison::default();
    for entry in entries {
        match entry.op {
            DiffOp::Same => {
                comparison.same += 1;
                continue;
            }
            DiffOp::Changed => comparison.changed += 1,
            DiffOp::Removed => comparison.removed += 1,
            DiffOp::Added => comparison.added += 1,
        }
        comparison.entries.push(TurnDiff {
            op: entry.op,
            left_turn: entry.left_index.map(|index| index + 1),
            right_turn: entry.right_index.map(|index| index + 1),
            left_prompt: entry
                .left_index
                .map(|index| left_turns[index].prompt.clone()),
            right_prompt: entry
                .right_index
                .map(|index| right_turns[index].prompt.clone()),
        });
    }
    comparison
}

pub fn compare_touched_files(left: &SessionState, right: &SessionState) -> FileComparison {
    let left_files: std::collections::BTreeSet<String> =
        crate::store::changed_files(left).into_iter().collect();
    let right_files: std::collections::BTreeSet<String> =
        crate::store::changed_files(right).into_iter().collect();
    FileComparison {
        only_left: left_files.difference(&right_files).cloned().collect(),
        only_right: right_files.difference(&left_files).cloned().collect(),
        shared: left_files.intersection(&right_files).cloned().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_provider::Message;

    fn state(id: &str, messages: Vec<Message>) -> SessionState {
        SessionState {
            schema_version: crate::store::SESSION_SCHEMA_VERSION,
            id: id.to_string(),
            created_at: 1,
            updated_at: 2,
            cwd: "/work".to_string(),
            model: "mock-model".to_string(),
            parent_id: None,
            origin_id: None,
            label: None,
            title: Some("same task".to_string()),
            agent_mode: None,
            tags: Vec::new(),
            pinned: false,
            folder: None,
            bookmarks: Vec::new(),
            messages,
            todos: Vec::new(),
            usage: TokenUsage::default(),
            cost_usd: Some(0.01),
        }
    }

    fn tool_result_message(text: &str) -> Message {
        Message::new(
            Role::Tool,
            vec![Content::tool_result("call_1", text, false)],
        )
    }

    #[test]
    fn identical_transcripts_report_no_changes() {
        let messages = vec![
            Message::user("fix the test"),
            Message::new(
                Role::Assistant,
                vec![
                    Content::text("running tests"),
                    Content::tool_use(
                        "call_1",
                        "shell",
                        serde_json::json!({"command": "cargo test"}),
                    ),
                ],
            ),
            tool_result_message("ok"),
        ];
        let left = state("a", messages.clone());
        let right = state("b", messages);
        let diff = diff_transcripts(&left, &right, &DiffOptions::default());
        assert!(diff.identical());
        assert_eq!(diff.same, 4);
        assert_eq!(diff.changed, 0);
        assert_eq!(diff.left.turns, 1);
        assert_eq!(diff.right.steps, 4);
    }

    #[test]
    fn changed_tool_call_pairs_into_a_single_entry() {
        let left = state(
            "a",
            vec![
                Message::user("run the tests"),
                Message::new(
                    Role::Assistant,
                    vec![Content::tool_use(
                        "call_1",
                        "shell",
                        serde_json::json!({"command": "cargo test"}),
                    )],
                ),
            ],
        );
        let right = state(
            "b",
            vec![
                Message::user("run the tests"),
                Message::new(
                    Role::Assistant,
                    vec![Content::tool_use(
                        "call_9",
                        "shell",
                        serde_json::json!({"command": "cargo test --lib"}),
                    )],
                ),
            ],
        );
        let diff = diff_transcripts(&left, &right, &DiffOptions::default());
        assert!(!diff.identical());
        assert_eq!(diff.same, 1);
        assert_eq!(diff.changed, 1);
        let changed = diff
            .entries
            .iter()
            .find(|entry| entry.op == DiffOp::Changed)
            .unwrap();
        assert_eq!(changed.kind, "tool_call");
        assert_eq!(
            changed.left.as_deref(),
            Some("shell {\"command\":\"cargo test\"}")
        );
        assert_eq!(
            changed.right.as_deref(),
            Some("shell {\"command\":\"cargo test --lib\"}")
        );
    }

    #[test]
    fn added_and_removed_steps_are_reported_in_order() {
        let left = state(
            "a",
            vec![
                Message::user("do it"),
                Message::assistant("left answer"),
                Message::user("follow up"),
            ],
        );
        let right = state(
            "b",
            vec![
                Message::user("do it"),
                Message::assistant("right answer"),
                Message::user("follow up"),
                Message::assistant("extra"),
            ],
        );
        let diff = diff_transcripts(&left, &right, &DiffOptions::default());
        let ops: Vec<DiffOp> = diff.entries.iter().map(|entry| entry.op).collect();
        assert_eq!(
            ops,
            vec![DiffOp::Same, DiffOp::Changed, DiffOp::Same, DiffOp::Added]
        );
        assert_eq!(diff.added, 1);
        assert_eq!(diff.removed, 0);
    }

    #[test]
    fn thinking_is_excluded_by_default_and_included_on_request() {
        let messages_left = vec![Message::new(
            Role::Assistant,
            vec![
                Content::thinking("private reasoning one"),
                Content::text("answer"),
            ],
        )];
        let messages_right = vec![Message::new(
            Role::Assistant,
            vec![
                Content::thinking("private reasoning two"),
                Content::text("answer"),
            ],
        )];
        let left = state("a", messages_left);
        let right = state("b", messages_right);
        let default_diff = diff_transcripts(&left, &right, &DiffOptions::default());
        assert!(default_diff.identical());
        assert_eq!(default_diff.same, 1);
        let with_thinking = diff_transcripts(
            &left,
            &right,
            &DiffOptions {
                include_thinking: true,
                ignore_whitespace: false,
            },
        );
        assert!(!with_thinking.identical());
        assert_eq!(with_thinking.changed, 1);
        assert_eq!(with_thinking.entries[0].kind, "thinking");
    }

    #[test]
    fn ignore_whitespace_treats_reformatted_text_as_equal() {
        let left = state("a", vec![Message::assistant("one   two\nthree")]);
        let right = state("b", vec![Message::assistant("one two three")]);
        let exact = diff_transcripts(&left, &right, &DiffOptions::default());
        assert_eq!(exact.changed, 1);
        let relaxed = diff_transcripts(
            &left,
            &right,
            &DiffOptions {
                include_thinking: false,
                ignore_whitespace: true,
            },
        );
        assert!(relaxed.identical());
    }

    #[test]
    fn canonical_json_sorts_object_keys() {
        let value = serde_json::json!({"b": 1, "a": {"d": 2, "c": [3, {"z": 1, "y": 2}]}});
        assert_eq!(
            canonical_json(&value),
            "{\"a\":{\"c\":[3,{\"y\":2,\"z\":1}],\"d\":2},\"b\":1}"
        );
    }

    #[test]
    fn large_transcript_falls_back_to_paired_diff() {
        let mut left_messages = Vec::new();
        let mut right_messages = Vec::new();
        for index in 0..2100 {
            left_messages.push(Message::user(format!("prompt {index}")));
            right_messages.push(Message::user(format!("prompt {index}")));
        }
        right_messages.push(Message::assistant("done"));
        let left = state("a", left_messages);
        let right = state("b", right_messages);
        let diff = diff_transcripts(&left, &right, &DiffOptions::default());
        assert_eq!(diff.same, 2100);
        assert_eq!(diff.added, 1);
        assert!(diff.entries.last().unwrap().op == DiffOp::Added);
    }

    fn write_message(path: &str) -> Message {
        Message::new(
            Role::Assistant,
            vec![Content::tool_use(
                "call_1",
                "write",
                serde_json::json!({"path": path, "content": "x"}),
            )],
        )
    }

    #[test]
    fn compare_turns_reports_changed_and_added_turns() {
        let left = state(
            "a",
            vec![
                Message::user("fix the failing test"),
                Message::assistant("done a"),
                Message::user("add docs"),
                Message::assistant("done b"),
            ],
        );
        let right = state(
            "b",
            vec![
                Message::user("fix the flaky test"),
                Message::assistant("done a"),
                Message::user("add docs"),
                Message::assistant("done b"),
                Message::user("ship it"),
                Message::assistant("shipped"),
            ],
        );
        let comparison = compare_turns(&left, &right);
        assert_eq!(comparison.same, 1);
        assert_eq!(comparison.changed, 1);
        assert_eq!(comparison.added, 1);
        assert_eq!(comparison.removed, 0);
        assert_eq!(
            comparison
                .entries
                .iter()
                .map(|entry| entry.op)
                .collect::<Vec<_>>(),
            vec![DiffOp::Changed, DiffOp::Added]
        );
        assert_eq!(comparison.entries[0].left_turn, Some(1));
        assert_eq!(comparison.entries[0].right_turn, Some(1));
        assert_eq!(
            comparison.entries[0].left_prompt.as_deref(),
            Some("fix the failing test")
        );
        assert_eq!(
            comparison.entries[0].right_prompt.as_deref(),
            Some("fix the flaky test")
        );
        assert_eq!(comparison.entries[1].left_turn, None);
        assert_eq!(comparison.entries[1].right_turn, Some(3));
        assert_eq!(
            comparison.entries[1].right_prompt.as_deref(),
            Some("ship it")
        );
    }

    #[test]
    fn compare_turns_treats_a_changed_answer_as_a_changed_turn() {
        let left = state(
            "a",
            vec![Message::user("do it"), Message::assistant("left answer")],
        );
        let right = state(
            "b",
            vec![Message::user("do it"), Message::assistant("right answer")],
        );
        let comparison = compare_turns(&left, &right);
        assert_eq!(comparison.same, 0);
        assert_eq!(comparison.changed, 1);
        assert_eq!(comparison.entries[0].left_turn, Some(1));
        assert_eq!(comparison.entries[0].right_turn, Some(1));
    }

    #[test]
    fn compare_touched_files_splits_only_left_only_right_and_shared() {
        let left = state(
            "a",
            vec![
                Message::user("write files"),
                write_message("src/a.rs"),
                write_message("src/shared.rs"),
            ],
        );
        let right = state(
            "b",
            vec![
                Message::user("write files"),
                write_message("src/b.rs"),
                write_message("src/shared.rs"),
            ],
        );
        let files = compare_touched_files(&left, &right);
        assert_eq!(files.only_left, vec!["src/a.rs".to_string()]);
        assert_eq!(files.only_right, vec!["src/b.rs".to_string()]);
        assert_eq!(files.shared, vec!["src/shared.rs".to_string()]);
    }
}
