# Background jobs

Background jobs are shell commands that outlive a turn, the TUI, and even a
restart of the `tipple` process. They are useful for long builds, test suites,
watching a server log, or any command the model should kick off without
blocking its turn.

Each job is stored under `<state dir>/jobs/` (default
`~/.local/state/tippletree/jobs/`, override with `TIPPLE_JOBS_DIR`):

| File | Contents |
| --- | --- |
| `<id>.json` | job record: id, command, cwd, pid and process start time, start/end time, status, exit code, log path |
| `<id>.log` | combined stdout and stderr, appended as the process writes |
| `<id>.exit` | exit code written by the wrapper when the process finishes |

Jobs are started in their own session (`setsid`) so they keep running when
the agent exits, and their status is reconciled on read: a missing exit file
with a dead pid is reported as `lost`. Output is tailed from the log file by
seeking to the last N bytes, so large logs never load entirely into memory.
Because every read reconciles against `<id>.exit` and the recorded pid, jobs
survive a `tipple` restart: a job that finished while no process was watching
keeps its exit code, a job whose pid died without an exit file becomes `lost`,
a pid that has since been reused by an unrelated process is recognised by the
recorded process start time and reported as `lost` instead of `running`, and
log tails stay readable.

## Model tool: `background_jobs`

The model can manage jobs directly with the `background_jobs` tool:

| Action | Arguments | Result |
| --- | --- | --- |
| `start` | `command`, optional `cwd` | job id, pid, status, command |
| `list` | — | every known job, newest first |
| `output` | `id`, optional `lines` (default 40) | job status plus the output tail |
| `wait` | `id`, optional `timeout_ms` (default 60000, max 600000) | blocks until the job ends or the timeout expires, then returns status, exit code, and output tail |
| `kill` | `id` | sends SIGTERM to the job process group, escalating to SIGKILL, then reports `killed` |

`start` respects the active sandbox's cwd checks like the `shell` tool. A
started job returns immediately; the model can `wait` in the same turn or check
on it in a later turn.

## CLI: `tipple jobs`

```sh
tipple jobs list [--json]
tipple jobs show <id> [--tail N] [--json]
tipple jobs attach <id> [--lines N]
tipple jobs logs <id> [--lines N]
tipple jobs kill <id>
tipple jobs wait <id> [--timeout N] [--json]
tipple jobs watch [--once] [--notify] [--interval-ms N]
```

- `list` prints id, status, elapsed time, pid, and command. `--json` prints
  an array with one record per job (`id`, `command`, `cwd`, `pid`, `status`,
  `exitCode`, `startedAtMs`, `endedAtMs`, `elapsedMs`, `logPath`, `running`),
  and `[]` when there are no jobs.
- `show` prints the metadata plus the last `--tail` lines (default 30). The
  log is read from its last 512 KiB only, so a huge log is never loaded whole.
  `--json` emits the same job record fields as `list --json` plus an `output`
  string holding those tail lines.
- `attach` prints the last `--lines` lines (default 20) and then follows the
  log until the job finishes.
- `logs` follows the log like `tail -f`: it prints the last `--lines` lines
  (default 10), then streams new bytes until the job ends. It survives log
  rotation: when the log file is truncated or replaced it prints a
  `[log rotated]` marker and reads the new file from the start.
- `kill` stops a running job and prints its final status.
- `wait` blocks until the job ends or `--timeout` seconds pass (default 60).
  It exits 0 only when the job exited with code 0, and exits 1 when the job
  is still running at the timeout (`job <id> still running after Ns` on
  stdout, a `did not finish within Ns` line on stderr) or ended failed,
  killed, or lost. `--json` prints the job record (`id`, `command`, `cwd`,
  `pid`, `status`, `exitCode`, `startedAtMs`, `endedAtMs`, `elapsedMs`,
  `logPath`, `running`) instead of the status line and keeps the same exit
  code.
- `watch` waits for the running jobs to finish and prints one line per
  completion (`job <id> exited (code 0) · <command>`), exiting 1 when any of
  them failed. `--once` reports the current state and returns, `--notify` also
  emits the terminal notification (OSC 777, bell, and
  `TIPPLETREE_NOTIFY_COMMAND`) for each finished job, and `--interval-ms`
  sets the poll interval (default 1000).

## TUI

- Press `7` (or open the command palette and choose **Panel: Jobs**) to show
  the Jobs side-panel tab. It lists every job with a status dot, elapsed time,
  and command, followed by the newest job's output tail.
- The status bar shows a `● N jobs` chip while any background job is running.
- The panel refreshes when opened, after tool activity, and once a second
  while the TUI is running.
- When a job finishes while the TUI window is unfocused, the TUI sends the
  same completion notice once per job (only with notifications enabled, and
  only for jobs it saw running, so restarts do not re-notify).

## App-server

`tipple serve` exposes background jobs to editor clients:

- Method `jobs/list` returns `{ "jobs": [ ... ] }`.
- Method `jobs/kill` with `{ "id": "job-..." }` stops a job and returns it.
- Notification `jobs/update` carries `{ "jobs": [ ... ] }` and is sent on
  `initialize` when jobs exist, after `background_jobs` tool calls, on turn
  completion, and whenever job state changes while the server is idle.

Each job object contains `id`, `command`, `cwd`, `pid`, `status`
(`running`, `exited`, `killed`, or `lost`), `exitCode`, `startedAtMs`,
`endedAtMs`, `elapsedMs`, `logPath`, and `running`.

## Related docs

- [Command reference](commands.md)
- [Server protocol](server-protocol.md)
- [Configuration reference](configuration.md)
