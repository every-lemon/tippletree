# Persistent interpreter kernels

The `kernel` tool keeps long-lived `python`, `node`, or `ruby` processes so
the agent can run snippets repeatedly with state preserved (variables,
imports, definitions) instead of spawning a new interpreter per call.

## Session model

A session is named and tied to one interpreter:

- `language`: `python` (runs `python3`), `node` (runs `node`), or `ruby`
  (runs `ruby`); defaults to `python`. The tool also accepts the aliases
  `python3`/`py`, `nodejs`/`javascript`/`js`, and `rb` (case-insensitive),
  though the schema enum lists only the three canonical names.
- `session`: session name; defaults to the language name (one session per
  language unless you name others).

Sessions start on first use, stay alive between tool calls, and run in the
workspace directory with the sandbox's scrubbed environment when a sandbox is
active. A request for a session name that already exists with a different
language is rejected.

## Actions

| Action | Parameters | Result |
| --- | --- | --- |
| `run` (default) | `code`, optional `language`, `session`, `timeout_ms` | executes the snippet and returns captured stdout, stderr, a trailing expression value as `=> ...`, or `error: ...` |
| `restart` | optional `language`, `session` | stops the session if present and starts a fresh interpreter |
| `list` | none | each session with its language and `running (pid ...)`, `running (busy)` while a call is in flight, or `exited (...)` status |
| `close` | optional `session` | closes that session, or every session when omitted |

```json
{"code": "import math\nx = math.factorial(5)\nprint('ready')"}
{"code": "x + 1"}
{"action": "restart"}
{"action": "list"}
{"action": "close"}
```

The snippet result is the captured output followed by `=> repr(value)` when
the last statement is an expression and produces a non-null value. Errors
include the exception type and message (`ZeroDivisionError: division by
zero`, `NameError: name 'x' is not defined`) and keep the session alive.

## Timeouts and recovery

`timeout_ms` bounds one snippet (default 30000, maximum 600000). A snippet
that exceeds it returns `timed out after N ms; session <name> was stopped` and
the stuck interpreter is killed; the next `run` starts a fresh session. A
session whose interpreter exits unexpectedly or returns an unframed response is
also stopped so the next `run` spawns a fresh one instead of reusing a dead
process. Other errors (exceptions, syntax errors) leave the session intact.

## Interpreter availability

A missing binary returns a tool error naming the interpreter, for example
`ruby is not installed or not available on PATH`. Python and Node snippets
capture console/stdout output at the language level: Python redirects
`sys.stdout`/`sys.stderr`, Node replaces the execution context's `console`
output stream, and Ruby swaps `$stdout`/`$stderr`. Output written directly to
the process file descriptor from native extensions or child processes is not
captured and stays outside the session protocol.

## Limits

Session output is capped at 20000 characters per call, and one kernel response
line is capped at 16 MiB. Sessions live in the tool instance for the run;
`close` sends end-of-input and kills the process.
