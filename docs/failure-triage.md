# Failure triage

Failed shell commands and build/test output are classified so the agent can
pick the right recovery step before trying again.

## Automatic shell annotation

When a `shell` command exits nonzero, the tool result ends with a
`[failure triage] <category>: <summary>` line naming the most likely failure
class and the first matching error line.

## `triage_failure` tool

The agent can also classify any captured output directly:

```json
{
  "output": "error[E0425]: cannot find value `x`\nerror: could not compile `demo`",
  "command": "cargo check",
  "exit_code": 101
}
```

The result reports `failure category`, `summary`, optional `command` and
`exit code`, and a short `next steps` list.

## Categories

| Category | Typical matches | Suggested next step |
| --- | --- | --- |
| `timeout` | timed out, deadline exceeded | raise the timeout or split the command |
| `permission` | permission denied, EACCES | check permissions or sandbox mode |
| `missing-dependency` | command not found, module not found | install the tool or package |
| `network` | DNS failure, connection refused, HTTP 429/5xx | check connectivity or retry with backoff |
| `build` | compiler errors, syntax/type errors | fix the reported errors before rerunning |
| `test` | test result: FAILED, assertion failed | reproduce with the single failing test |
| `not-found` | no such file or directory, 404 | verify the path relative to the workspace |
| `runtime` | panic, traceback, segmentation fault | inspect the stack trace or enable logging |
| `unknown` | anything else | inspect the raw output manually |

Categories are matched in priority order (`timeout`, `permission`,
`missing-dependency`, `lint`, `provider`, `network`, `build`, `test`,
`not-found`, `runtime`) so a build error that also mentions a DNS timeout is
reported by its most specific recovery path.

## Failure ladder

The agent loop turns a triage category into a recovery ladder. When a tool
result or provider stream fails, the loop classifies the failure and retries
with the strategy for that class instead of repeating the same call blindly.
Only when the ladder is exhausted does the run stop and escalate to the user.

| Class | Tool output or error signal | Strategy | Rungs |
| --- | --- | --- | --- |
| `compile_error` | `error[E…]`, `could not compile`, syntax or type errors | fix the first compiler error, then rebuild before any test | 3 |
| `test_failure` | `test result: FAILED`, `panicked at`, assertion failures | rerun the single failing test, fix the implementation rather than the test | 3 |
| `lint` | `clippy::`, `would reformat`, eslint output | run the formatter and linter fixer, resolve remaining warnings | 2 |
| `network` | DNS, connection refused, TLS, 429/5xx | check connectivity, retry once, report the blocked host | 2 |
| `provider` | provider or stream errors (rate limit, overloaded, context length) | retry on the fallback route, then back off | 2 |
| `permission` | `permission denied` tool results | no retry: escalate to the user straight away | 0 |

Each rung appends a short `[failure ladder] <class> failed; <strategy>`
message for the next model turn. When the last rung is spent the loop records
the escalation, adds a `[failure ladder] <class> — … escalating to the user`
note and stops the run.

Every rung that resolves a failure is recorded on the session as a
`failure_ladder` event with the class, rung and whether it resolved or
escalated. The session stats line at the end of `tipple run` lists them, for
example `[4 turns · 1200 in / 300 out tokens · failures: compile_error@2]`,
and the same records stream on the structured event channel as
`FailureLadder` events.

The number of rungs per class is capped by
`LoopConfig::with_failure_ladder(max_attempts)` (default 3), so a class with a
smaller per-class limit keeps its own limit.
