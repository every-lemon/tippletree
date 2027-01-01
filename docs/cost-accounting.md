# Cost accounting per request

Every provider request is priced and recorded on its own, so the loop can tell
you what one turn cost, what the session has cost so far, and how much of the
spend came from cache tokens.

## What one request records

Each request writes one `UsageRecord` to the usage ledger
(`<state dir>/usage/ledger.jsonl`) with the prompt, completion, cache
creation, cache read, and cost figures for that request:

| Field | Meaning |
| --- | --- |
| `turn` | turn number the request belongs to |
| `request` | running request number within the session |
| `input_tokens` | prompt tokens billed at the full input rate |
| `cache_creation_input_tokens` | prompt tokens written to the cache |
| `cache_read_input_tokens` | prompt tokens served from the cache |
| `output_tokens` | completion tokens |
| `cost_usd` | request cost from the model's pricing |

Records written before turn tagging read back with `turn = 0` and `request = 0`
and still count toward the daily, model, and provider totals; they are left out
of the per-turn rows.

## Cache-aware pricing

The cost of one request follows the provider's cache multipliers:

| Token kind | Rate |
| --- | --- |
| prompt | `input` |
| completion | `output` |
| cache write | `input × 1.25` |
| cache read | `input × 0.1` |

When the model carries no pricing, the request cost stays unknown (`null` on
the event, `0.0` in the ledger) and the session total reports no cost instead
of a fake zero.

## Events and the loop outcome

Each request emits `AgentEvent::RequestUsage { turn, request, provider, model,
usage, cost_usd }` before the per-turn `AgentEvent::Usage` snapshot, so a
subscriber sees the exact request that moved the totals.

`LoopOutcome::turn_usage` carries the per-turn ledger summary for the run: one
`TurnUsage { turn, totals }` row per turn with requests, every token field, and
cost.

## Reading the numbers

- `tipple usage` prints the daily, model, and provider breakdown plus the
  latest session's running cost and one row per turn.
- `tipple usage --json` adds a `session` object with `session`, `total`, and
  `turns` (each with `turn`, `requests`, `cost_usd`, `input_tokens`,
  `output_tokens`), or `null` when the ledger has no session rows.
- The TUI Usage tab shows the live session cost, the session's request and
  token totals, and a row per turn with its cost and tokens.

## Budgets

`[budget] session_usd` and `daily_usd` caps are checked after every request:
each `budget.warn_at` threshold (default 80%) raises one `BudgetWarning` for
that scope and threshold, and reaching the cap raises `BudgetExceeded` and
stops the turn. Daily spend is read back from the ledger, so the cap spans
sessions.
