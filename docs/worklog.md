# Worklog and time tracking

`tipple worklog` records time spent on tasks, attributed to a task name and
optionally to a session id. Entries live in the state directory under
`worklog/`: completed entries in `entries.jsonl` and the running timer in
`active.json`.

A line in `entries.jsonl` that does not parse is skipped instead of failing the whole read, matching the usage ledger and session store, so a torn write does not block `list`, `summary`, or `stop`.

## Commands

```sh
tipple worklog start "fix parser crash" --session 1a2cd91e9c3f34405
tipple worklog status
tipple worklog stop
tipple worklog add "write release notes" --minutes 25 --note "changelog"
tipple worklog list
tipple worklog list --session 1a2cd91e9c3f34405 --since 7
tipple worklog summary
tipple worklog summary --json
```

| Command | Meaning |
| --- | --- |
| `tipple worklog` / `status` | show the running timer, if any |
| `tipple worklog start <task> [--session <id>]` | start a timer (one at a time) |
| `tipple worklog stop` | stop the timer and append an entry with the elapsed time |
| `tipple worklog add <task> --minutes <n> [--session <id>] [--note <text>]` | log a completed entry without a timer |
| `tipple worklog list [--session <id>] [--task <text>] [--since <days>] [--json]` | list entries, newest last, with filters |
| `tipple worklog summary [--session <id>] [--task <text>] [--since <days>] [--json]` | totals by task and by session |

## Entry format

Each entry records `id`, `session_id`, `task`, `started_at`, `ended_at`,
`duration_ms`, and an optional `note`. `list` prints a timestamp, the
duration (`45s`, `25m`, `1h 5m`), the task, and the session id; `summary`
groups the filtered entries by task and by session, sorted by time spent.
