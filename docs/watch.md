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

Watch stops early in three cases: a fix command that fails, unchanged failure
output after a fix (no progress), and the attempt cap. It exits non-zero
whenever the command is not green at the end, and its transcript lists each
attempt, the exit code, and the fix step.

## Flags

| Flag | Default | Meaning |
| --- | --- | --- |
| `--max-attempts <N>` | `3` | how many times to run the command |
| `--timeout-secs <S>` | `600` | per-attempt (and fix-command) timeout |
| `--fix <CMD>` | unset | shell command used to fix failures instead of the agent |
| `--no-agent` | off | never invoke the agent; only `--fix` can repair failures |

Use `--fix` for deterministic repairs such as `cargo fmt` or
`cargo clippy --fix`; leave it off to let the agent edit the code.
