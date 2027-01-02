# Hooks

Hooks run shell commands at lifecycle events. They are configured in
`config.toml` under `[[hooks.entries]]` and executed in the workspace root with
the sandbox's scrubbed environment and resource limits.

## Events

| Event | When it runs | Tool matcher applies |
| --- | --- | --- |
| `session_start` | Before the first turn | No |
| `user_prompt_submit` | Each turn after the user prompt is known | No |
| `pre_tool_use` | Before a tool call executes | Yes |
| `post_tool_use` | After a tool result or denial | Yes |
| `permission_decision` | After `pre_tool_use`, before the permission gate | Yes |
| `agent_stop` | After the loop stops | No |

A hook entry has `event`, optional `matcher` (glob against the tool name, empty
or `*` matches everything), `command` (passed to `bash -c`), and `timeout` in
milliseconds (default `10000`).

```toml
[[hooks.entries]]
event = "pre_tool_use"
matcher = "write*"
command = "/home/me/.config/tippletree/hooks/deny-secrets.sh"
timeout = 2000
```

## Payload and environment

The hook receives a JSON object on stdin with `event`, `session_id`,
`tool_name` and `tool_args` for tool events, `cwd`, `recent_context`, and
event-specific fields (`prompt`, `tool_result`, `tool_is_error`,
`permission`, `stop_reason`). Recent context is a short list of the latest
messages (`role`, `content`).

Hooks also receive `TIPPLETREE_HOOK_EVENT`, `TIPPLETREE_HOOK_TOOL_NAME`,
`TIPPLETREE_HOOK_CWD`, and `TIPPLETREE_HOOK_SESSION_ID` (the same values are
available with a `TIPPLE_HOOK_` prefix) plus the sandbox's scrubbed command
environment.

## Exit codes

| Code | Effect |
| --- | --- |
| `0` | Pass. Stdout may contain JSON with `decision` (`allow`/`deny`), `reason`, `context`, or `args`; an `allow` decision on `pre_tool_use` or `permission_decision` bypasses an ask gate while explicit deny rules still win. A `tool_result` (or `result`) string from `post_tool_use` replaces the tool result before it is shown to the model. For `session_start` and `user_prompt_submit`, plain stdout is injected as additional model context. |
| `2` | Block. The trimmed stderr is surfaced as the block reason to the model and user. For `pre_tool_use` and `permission_decision` the tool call is prevented; other events record the reason as a warning and context. |
| Other | Warn and continue. The failure is reported as a warning without blocking. |

Timeouts and spawn failures produce a friendly warning or block result rather
than a panic. Stdout and stderr are capped at 64 KiB per hook; truncated output
ends with a `[hook output truncated after 64 KiB]` marker. Hooks run without
pipe deadlocks by draining output concurrently with stdin. Hook output never
reaches the terminal directly: it is read through pipes, and terminal control
sequences (ANSI colour codes, cursor moves, OSC titles) are stripped before
any of it is used as a block reason, warning, or injected context, so a noisy
hook cannot corrupt the TUI's alternate-screen render.

## CLI

```sh
tipple hooks list
tipple hooks test pre_tool_use --tool write
tipple hooks test session_start
```

`tipple hooks test <event> [--tool <name>]` runs the matching entries against a
sample payload and prints each result (`pass`, `blocked`, `warning`, or
`error`) with its reason or injected context.
