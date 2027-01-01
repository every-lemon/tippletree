# Failure log analyzer

`tipple failure-log` reads a stack trace or CI log, resolves its frames to
workspace files and lines, ranks the likely culprit, and shows the surrounding
source plus the last commit that touched each candidate file.

```sh
tipple failure-log crash.log
cargo test 2>&1 | tipple failure-log -
tipple failure-log ci.log --context 5 --top 3 --json
```

| Flag | Meaning |
| --- | --- |
| `[file]` | log file; omit it or pass `-` to read stdin |
| `--context <n>` | source lines shown around each frame (default 3) |
| `--top <n>` | maximum ranked culprits (default 3) |
| `--json` | emit `{ failures, frames, culprits, warnings }` |

Recognised inputs: Rust panics, Rust backtraces, Cargo test failures, Python
tracebacks, JavaScript/TypeScript stacks, Go panics, compiler error locations,
and bare `file:line:column` references. Frames under stdlib, cargo registry, and
`node_modules` are marked external and ranked below project frames. Empty or
unrecognised input produces an empty report instead of an error.

See [failure-triage.md](failure-triage.md) for automatic failure classification
in the build loop and the `triage_failure` tool.
