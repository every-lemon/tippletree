# Issue triage

`tipple issue triage` inspects open issues, applies rule-based labels, flags
near-duplicates, picks an assignee, and proposes a plan. It runs as a dry run
by default; `--apply` writes the labels, assignee, and plan comment back to
the tracker. The same work is available as the `issue_triage` agent tool.

## Usage

```sh
tipple issue triage                  # dry run over open issues
tipple issue triage 12 15 --apply    # triage specific issues and apply
tipple issue triage --limit 20 --json
tipple issue triage --apply --no-comment
```

Global flags (`--provider github|linear`, `--repo owner/name`, `--json`) apply
as for the other `tipple issue` commands. Applying needs GitHub (labels and
assignees are GitHub-only in this integration; Linear issues still get the
plan comment).

## What it decides

- **Labels** — each `[[issues.triage.rules]]` entry matches when any keyword
  or file path appears in the issue title or body. Labels already on the issue
  are skipped.
- **Duplicates** — every open issue is scored against the others with a
  weighted token overlap (title tokens count double). Matches at or above
  `duplicate_threshold` are listed with their percentage, best first.
- **Assignee** — an existing assignee is kept. Otherwise a matching rule's
  `assignee` wins; with no rule match, the least-loaded login from
  `assignees` is chosen (counting currently assigned open issues, ties broken
  by config order).
- **Plan** — a markdown checklist tailored to the labels (bug, enhancement,
  docs, question), naming the matched paths and any duplicate candidates.

## Configuration

```toml
[issues.triage]
assignees = ["alice", "bob"]
duplicate_threshold = 0.5
comment = true
limit = 10

[[issues.triage.rules]]
label = "area:parser"
keywords = ["parser", "tokenizer"]
paths = ["src/parser.rs"]
assignee = "alice"

[[issues.triage.rules]]
label = "bug"
keywords = ["crash", "panic", "regression"]
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `rules` | array of tables | `[]` | label rules with `label`, `keywords`, `paths`, and optional `assignee` |
| `assignees` | array of strings | `[]` | eligible assignees for least-loaded assignment |
| `duplicate_threshold` | number 0–1 | `0.5` | minimum similarity score to report a duplicate |
| `comment` | bool | `true` | post the plan as a comment when applying |
| `limit` | integer | `10` | maximum issues triaged per run (`--limit` overrides) |
