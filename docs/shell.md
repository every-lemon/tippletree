# Shell tool and persistent sessions

The `shell` tool runs commands through bash. By default it keeps one
long-lived bash process per session so working directory, exported
environment variables, functions, aliases, and shell history persist between
calls, the way a terminal session does.

- `cd subdir` in one call is still in effect for the next call.
- `export FOO=bar` carries over to later calls.
- Multiline scripts, functions, and loops define state for later calls.
- `cwd` on a call switches the persistent session's directory before running
  and is remembered afterwards.
- `timeout_ms` bounds each call (default 120000 ms). A timed-out command kills
  the shell process group and resets the session; the next call starts fresh.
- A command that exits the shell (`exit`, `exec`) closes the session; the tool
  reports it and starts a new session on the next call.
- Output is the combined stdout and stderr (stderr is merged in the session),
  truncated at 100000 characters.

## Configuration

```toml
[tools.shell]
persistent = true
```

Set `persistent = false` to run every command in a fresh `bash -c` process
with no shared state (the previous behaviour). The session inherits the
sandbox environment, working directory checks, and resource limits.

Persistent shell calls within one agent loop are serialized through a shared
session handle, so parallel shell tool calls do not interleave input or
output.

## Fix my last command

Every failing shell call records the command, exit status, output tail, and
working directory in `<state dir>/last-error.json`. `tipple fix-last` reads
that record, asks the agent to explain the failure, and prints a corrected
command it proposes (`COMMAND: <fix>`); `--run` executes the suggestion and
`--dry-run` prints the recorded failure and prompt without a model call. See
[commands.md](commands.md#tipple-fix-last).

To capture failures from your own terminal, add the hook printed by
`tipple shell-hook bash` (or `zsh` / `fish`) to your shell profile
(for example `eval "$(tipple shell-hook bash)"` in `~/.bashrc`). It calls
`tipple record-last` after a non-zero exit.
