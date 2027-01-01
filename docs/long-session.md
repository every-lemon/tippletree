# Long Session mode

Long Session mode is a bounded autonomous run: TippleTree keeps ticking on a
goal until it is met, the time window closes, no progress is made, errors
repeat, or a budget cap is reached. Each tick runs an agent turn, persists a
JSONL log entry, and emits a progress update.

## Config

```toml
[long_session]
enabled = false
start_at = "now"          # now, HH:MM, in 30m, or a Unix epoch
min_duration_secs = 0
max_duration_secs = 3600
tick_secs = 5
check_in_every_secs = 300
max_idle_ticks = 3
max_error_ticks = 3
max_turns_per_tick = 12
# turn_budget_usd = 0.50
# total_budget_usd = 5.00
```

The session records `started_at_ms`, `min_end_at_ms`, and `max_end_at_ms` in
its state file, so a resumed run keeps the original time window. The agent is
asked to end a reply with `GOAL_MET` when the goal is complete; the goal stop
is honored only after the minimum duration has elapsed.

## CLI

```sh
tipple run --long --goal "ship the release notes" "Draft and edit the release notes"
tipple run --long --start-at "in 10m" --min-duration 300 --max-duration 3600 \
  --tick-secs 10 --turn-budget 0.25 --total-budget 2.0 "Audit the repository"
tipple sessions long <session-id>
```

`--long` overrides the matching `[long_session]` values. Progress lines are
printed on stderr; the final report path is printed on completion.

## Persistence and resume

Long session files live under `$XDG_STATE_HOME/tippletree/long/`:

- `<id>.json` — resumable state (goal, prompt, config, time window, ticks,
  idle/error counts, cost, stop reason)
- `<id>.log.jsonl` — tick, check-in, waiting, and finish entries
- `<id>-report.md` — final markdown report

The session itself is a normal TippleTree session, so `tipple sessions long
<id>` reloads its history and continues after an interruption. A completed
long session can be resumed too; the state is updated in place.

## TUI

When `long_session.enabled = true`, submitting a prompt starts the bounded
loop in the TUI. The status bar shows `long <tick> <time> left (min <time>)`
while the session runs, and the finished report path is added to the
transcript.
