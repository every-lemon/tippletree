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
`missing-dependency`, `network`, `build`, `test`, `not-found`, `runtime`) so a
build error that also mentions a DNS timeout is reported by its most specific
recovery path.
