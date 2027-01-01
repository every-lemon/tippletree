# Debugging with a debug adapter (DAP)

TippleTree includes a Debug Adapter Protocol client that speaks JSON over
stdio, the same protocol editors use. The agent can launch a debug session,
manage breakpoints, step through execution, read stack frames and local
variables, evaluate expressions, and keep watches.

## Adapters

The adapter is detected from the program's extension, or set explicitly:

| Program | Language | Adapter |
| --- | --- | --- |
| `.rs`, `.c`, `.cc`, `.cpp`, `.cxx`, `.h`, `.hpp` | `lldb` | `lldb-dap` (fallback `lldb-vscode`) |
| `.py`, `.pyi` | `python` | `python3 -m debugpy.adapter` (install `debugpy`) |
| `.js`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.jsx` | `node` | `js-debug` (or set an adapter override) |

Override the adapter for any session with the `adapter` argument to
`debug_launch` or globally:

```toml
[tools.debug]
adapter = "python3 -m debugpy.adapter"
timeout = 10000
```

`timeout` bounds each adapter request in milliseconds (default 10000).

## Tools

### `debug_launch`

Launches the program under the adapter and returns a session id. Uses the
default tool permission and sandbox path checks, so launching a debugger is
gated by the same permission rules and sandbox rules as `shell`.

```json
{"program": "src/main.rs", "args": ["--flag"], "stop_on_entry": false}
```

### `debug_breakpoint`

Set, clear, or list breakpoints for the active session:

```json
{"action": "set", "path": "src/main.rs", "line": 12}
{"action": "set", "path": "app.py", "lines": [3, 7], "condition": "x > 1"}
{"action": "clear"}
{"action": "list"}
```

### `debug_step`

Resume or step the debuggee and wait for the next `stopped` or `terminated`
event. Returns the stop reason, top frame, and a compact variables panel:

```json
{"action": "continue"}
{"action": "next"}
{"action": "stepIn"}
{"action": "stepOut"}
{"action": "pause"}
```

### `debug_inspect`

Inspect state or evaluate expressions:

```json
{"action": "stack"}
{"action": "locals"}
{"action": "evaluate", "expression": "x * 2"}
{"action": "watch", "expression": "x * 2"}
{"action": "watches"}
{"action": "list"}
```

`locals`, `evaluate`, `step`, and `watches` results include a `panel` string
such as `x = 42  |  y = "hello"`, which the transcript tool card shows as a
compact variables preview.

### `debug_stop`

Sends `disconnect` with `terminateDebuggee: true`, then kills the adapter
process. Adapter children also use `kill_on_drop`, so a dropped session always
cleans up the debugger and debuggee.

## Notes

- A terminated or exited event removes the session automatically.
- Reverse requests from the adapter (for example `runInTerminal`) receive an
  unsupported response instead of hanging.
- Events that arrive while a request is pending (such as `output` or
  `initialized`) are queued, so launch ordering works with adapters that emit
  events before or after responses.
