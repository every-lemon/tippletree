# Review mode

Review mode pauses file-changing tool calls (`write` and `edit`) so each diff
hunk can be approved, rejected, or edited before anything is written.

Enable it in `config.toml`:

```toml
[review]
enabled = true
auto_approve = false
context_lines = 2
```

With `enabled = true` and `auto_approve = false`, both the TUI and
`tipple chat` route file changes through a review gate:

- **TUI**: a review overlay shows one hunk at a time. `↑`/`↓` select a hunk,
  `a` approves it, `r` rejects it, `e` edits its replacement lines, `A`/`R`
  approve or reject all hunks, and `Enter` applies the selected decisions.
  `Esc` rejects the whole change.
- **`tipple chat`**: for each hunk, answer `a` (approve), `r` (reject), or
  `e` (edit; enter replacement lines ending with a single `.`). The new file
  content is assembled from the accepted and edited hunks.

`auto_approve = true` skips the review prompt while leaving review enabled in
configuration. `tipple run` is non-interactive and does not use the review
gate.

The tool result reported back to the model records how many hunks were
applied, and a rejected change is returned as a tool error without touching
the file.

## Repository review checklist

A repo can declare a review checklist in `.tipple/review.md`. Bullet lines
(`- item`, `* item`) and numbered lines (`1. item`) become numbered items
(`R1`, `R2`, ...); checkboxes (`- [ ] item`) and headings are accepted, and
fenced code blocks are ignored.

The checklist is appended to the agent system prompt so every turn knows the
items it must satisfy. The second-opinion review gate also receives the
checklist and is asked to report an unmet item as a `high` finding whose
reason starts with the item id (`R2: ...`), which makes it block the change.
Inspect the active checklist with `tipple checklist [--json] [path]`.

```markdown
# Review checklist

- [ ] No `unwrap` in production code
- [ ] New behaviour is covered by tests
- Changelog updated
```

## Second-opinion review gate

The second-opinion gate sends the working-tree diff, task prompt, and a short
author summary to a different model route before a turn is considered done or
before a commit/PR, and returns structured findings with severity, file/line,
and reason. Enable it in `config.toml`:

```toml
[second_opinion]
enabled = true
provider = "anthropic"
model = "claude-sonnet-4-5"
trigger = "always"          # always | diff_threshold | commit_or_pr
min_diff_lines = 40
blocking_severities = ["critical", "high"]
timeout_secs = 45
fallback = []               # optional [[second_opinion.fallback]] routes
```

- The reviewer route is built through the same role routing/fallback chain as
  the rest of Tippletree (`[roles.reviewer]` and
  `[general].fallback_models`), and the writer's own provider/model is
  skipped so the reviewer uses a different route. If no different route is
  available, or every reviewer route times out/fails, the gate degrades to a
  warning and never hard-fails the turn.
- `trigger = "diff_threshold"` only runs once the diff has at least
  `min_diff_lines` lines. `commit_or_pr` runs when the task asks to commit,
  push, or open a PR. `always` reviews every non-empty diff.
- Findings are appended to the TUI/chat transcript and exposed as
  `second_opinion/started`, `second_opinion/report`, and
  `second_opinion/warning` events in the app-server/web UI. Blocking
  severities open a TUI/web dialog where the reviewer's findings must be
  acknowledged as resolved or explicitly overridden with a logged reason.
- In `tipple run`, blocking findings exit non-zero unless
  `--override-second-opinion "<reason>"` is passed (the override reason is
  logged to stderr).
- Run the gate manually against the working tree with
  `tipple review --diff`; blocking findings exit non-zero unless
  `--override-reason "<reason>"` is passed.
- Off by default. With `enabled = false` no reviewer call is made.

Example output:

```text
second opinion (anthropic/claude-sonnet-4-5): Found a parser edge case
  [high] src/parser.rs:42 — drops the final token when input ends with a comma
blocking findings require resolution or an explicit override
```

## Multi-agent review bots

Several reviewer bots can run over the same diff at once, each with its own
focus, and their findings are merged into one report. Run them with
`tipple review --bots`:

```sh
tipple review --bots                    # run every configured bot
tipple review --bots --bot security     # limit to specific bots
tipple review --bots --json             # machine-readable merged report
tipple review --bots --pr 42            # post findings as inline PR comments
```

Without configuration, five bots run: `correctness`, `security`, `tests`,
`performance`, and `docs`. Replace them through `[review_bots]`:

```toml
[review_bots]
timeout_secs = 60
blocking_severities = ["critical", "high"]

[[review_bots.bots]]
name = "security"
focus = "security"
prompt = "Look for injection, unsafe input handling, and permission mistakes."
# provider = "anthropic"  # optional overrides per bot
# model = "claude-sonnet-4-5"
# timeout_secs = 30
```

- Each bot runs concurrently with its own timeout through the same reviewer
  route used by the second-opinion gate. A bot that times out, fails, or names
  an unavailable provider is reported with its error without blocking the
  others.
- Findings that share a file, line, and normalized reason are merged into one
  entry that keeps the highest severity and every bot that raised it. The
  merged list is ranked by severity, then file and line.
- `--pr <number>` posts each merged finding that has a file and line as an
  inline PR review comment through `gh api`.
