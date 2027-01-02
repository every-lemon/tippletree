# Watch mode

`tipple watch` runs a failing command — a test, a build, a lint step — and
keeps fixing until it passes.

```sh
tipple watch cargo test -p tipple-loop
tipple watch --max-attempts 4 --timeout-secs 300 cargo test --workspace
tipple watch --fix "cargo fmt" -- cargo fmt -- --check
tipple watch --no-agent cargo test
```

Each attempt:

1. The command runs through `sh -c` in the current directory with a timeout.
2. On success, watch stops and prints `watch: green after N attempt(s)`.
3. On failure, the last 40 lines of output are handed to the agent as a fix
   prompt (`tipple run --cwd <dir> ...`), or to the `--fix` shell command when
   one is given.
4. The command runs again.

Each attempt captures its output to a log file and only the last 256 KiB of that
log is read back, so a chatty command cannot grow memory without bound.

Watch stops early in three cases: a fix command that fails, unchanged failure
output after a fix (no progress), and the attempt cap. It exits non-zero
whenever the command is not green at the end, and its transcript lists each
attempt, the exit code, the last lines of the failing output, and the fix step.

## Flags

| Flag | Default | Meaning |
| --- | --- | --- |
| `--max-attempts <N>` | `3` | how many times to run the command |
| `--timeout-secs <S>` | `600` | per-attempt (and fix-command) timeout |
| `--fix <CMD>` | unset | shell command used to fix failures instead of the agent |
| `--no-agent` | off | never invoke the agent; only `--fix` can repair failures |
| `--rerun` | off | change-driven mode: rerun the command whenever workspace files change |
| `--debounce-ms <MS>` | `300` | debounce window for bursts of file changes |
| `--poll-ms <MS>` | `250` | filesystem poll interval |
| `--max-runs <N>` | `0` | stop after N runs (0 = watch until interrupted) |
| `--clear` | off | clear the screen before each run |
| `--notify` | off | send a terminal notification when a run or the watch finishes |

Use `--fix` for deterministic repairs such as `cargo fmt` or
`cargo clippy --fix`; leave it off to let the agent edit the code.

With `--notify`, watch sends one terminal notification (OSC 777, the bell, and
`TIPPLETREE_NOTIFY_COMMAND` with `TIPPLETREE_NOTIFY_TITLE`/`_BODY`) when the
fix loop finishes — green, fix failure, no progress, or the attempt cap — and
one per run in `--rerun` mode, so a long watch running in another tab can tell
you it is done.

## Change-driven reruns

With `--rerun`, watch ignores the fix loop and instead reruns the command when
workspace files change:

```sh
tipple watch --rerun cargo test -p tipple-loop
tipple watch --rerun --debounce-ms 400 --clear cargo check --workspace
tipple watch --rerun --max-runs 3 cargo test
```

The watcher polls the workspace (skipping `target/`, `.git/`, `node_modules/`,
`.tippletree/`, `dist/`, `build/`, and `.next/`, and ignoring symlinked
directories so links out of the tree do not pull extra files in), waits for a
burst of changes to settle for `--debounce-ms`, and then runs the command once. Changes that
land while a run is in progress coalesce into a single follow-up run. Each run
prints `watch: change in <files> · run N: <command>`, a `watch: run N pass` or
`watch: run N fail (exit <code>) in <ms>ms` summary, and the last lines of
output. `--max-runs` and `--clear` bound and annotate the loop for scripts and
CI.
