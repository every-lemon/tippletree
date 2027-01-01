# Evals

`tipple eval` runs regression cases against a real provider (or `--demo`) in
isolated temporary workspaces and grades each case against file, output, and
command checks. Use it after prompt, tool, or routing changes to catch
regressions before they ship.

## Running suites

```sh
tipple eval suites                          # list built-in and project suites
tipple eval run core                        # built-in suite
tipple eval run prompts --model claude-sonnet-4-5
tipple eval run .tippletree/evals/team.toml --filter write-file --json
tipple eval run demo --demo                 # offline harness smoke test
tipple eval run golden --demo               # offline golden tasks for newest surfaces
```

`--demo` swaps in the scripted demo provider, which ignores the case prompt and
runs its fixed demo script (writes `tipple-demo.md`, reads it back, sets a
todo). Use the built-in `demo` suite with `--demo` to exercise the runner,
workspace isolation, and check plumbing end to end offline; the `core` suite
grades file checks against what a real model writes, so run it with a real
provider.

Suites resolve by path first, then by name in `.tippletree/evals/<name>.toml`
in the current directory, then among the built-in suites. `tipple eval`
without a subcommand lists suites.

`--provider` and `--model` override the suite and config defaults for the
whole run. `--filter <text>` runs only cases whose name contains the text.
`--json` prints a machine-readable report:
`{ suite, provider, model, cases: [{ name, passed, duration_ms, turns,
input_tokens, output_tokens, cost_usd, failures, error }] }`.

The command exits 0 when every case passes and 1 when any case fails or the
suite is invalid.

## Built-in suites

| Suite | What it covers |
| --- | --- |
| `core` | create a file, edit an existing file, run a command and check its output |
| `demo` | smoke test for the offline demo provider (writes and reads `tipple-demo.md`) |
| `golden` | offline golden tasks for compaction preview, session replay, patch, kernels, failure ladder, review bots, and test selection |
| `prompts` | concise single-word answer, useful capability summary without leaking instructions |

Built-ins are embedded in the binary, so they work from any directory. Add
your own under `.tippletree/evals/*.toml` in a repository to evaluate prompts
and tools against that project's conventions.

## Suite format

```toml
name = "team"
description = "Project regression checks"
model = "claude-sonnet-4-5"
provider = "anthropic"

[[cases]]
name = "write-file"
prompt = "Create result.txt containing the word hello."
max_turns = 4
timeout_secs = 120

[cases.files]
"config.txt" = "value = old\n"

[[cases.checks]]
type = "file_exists"
path = "result.txt"

[[cases.checks]]
type = "file_contains"
path = "result.txt"
text = "hello"

[[cases.checks]]
type = "output_contains"
text = "done"

[[cases.checks]]
type = "command"
command = "sh check.sh"
expect_exit = 0
stdout_contains = "checks-ok"
timeout_secs = 60
```

Each case runs in a fresh temporary workspace seeded from `[cases.files]`
(relative paths only; `..` and absolute paths are rejected). The agent runs
with the standard general agent, normal tools, and `max_turns` (default 8)
and `timeout_secs` (default 300). The workspace is deleted after grading.

## Checks

| Check | Passes when |
| --- | --- |
| `file_exists` (`path`) | the file exists in the case workspace |
| `file_contains` (`path`, `text`) | the file exists and contains `text` |
| `file_not_contains` (`path`, `text`) | the file exists and does not contain `text` |
| `file_equals` (`path`, `text`) | the file content matches exactly |
| `output_contains` (`text`) | the assistant's final text contains `text` |
| `output_not_contains` (`text`) | the assistant's final text does not contain `text` |
| `command` (`command`, optional `expect_exit` default 0, optional `stdout_contains`, optional `timeout_secs` default 60) | `bash -c <command>` runs in the case workspace with `TIPPLETREE_EVAL_BIN` pointing at the running `tipple` binary, exits with the expected code, and stdout contains the expected text |

Validation is strict: empty suites, duplicate case names, missing prompts,
cases without checks, invalid check types, and unsafe paths fail before any
model call.

## Output

```
eval core (anthropic / claude-sonnet-4-5)
PASS write-file (2.4s, 2 turns, 1320 in / 48 out, $0.0041)
FAIL edit-existing (1.1s, 1 turns, 980 in / 12 out)
  check: config.txt does not contain `new`
1 passed, 1 failed
```

Per-case failures print the failing check detail; runtime errors (provider
errors, timeouts, permission blocks) print an `error:` line and fail the case.
