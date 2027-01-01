# Subagents

TippleTree can delegate a self-contained task to a child agent run. The parent
model calls the `task` tool (or `parallel_tasks` for up to
`subagents.max_parallel` concurrent children), and only the child's concise
final answer plus usage/cost flows back into the parent's context.

## How a child runs

Each child gets:

- A fresh conversation context containing only the task prompt and its own
  system prompt (built-in `general`, `explore`, `plan`, or `testgen`, or any
  custom agent from `agents/*.md`).
- Its own session in the state directory, linked to the parent via
  `parent_id`; inspect saved sessions with `tipple sessions` or `/subagents` in
  `tipple chat`.
- An optional agent-specific or `subagents.types.<name>` model/provider and max
  turns.
- A tool allowlist: custom agent `tools`/`permissions` or the read-only
  `read`/`glob`/`grep` set for `explore` and `plan`.

Children cannot spawn further subagents: `task` and `parallel_tasks` are
removed from the child's tool set, which caps nesting depth at one child level.

Permissions and sandboxing still apply to the child. It receives a restricted
subagent view of the parent sandbox (ask rules become deny unless explicitly
allowed), can never gain tools or permissions the parent lacks, and denied
calls are reported without running them.

## Limits and lifecycle

Configure limits in `[subagents]`:

```toml
[subagents]
enabled = true
max_turns = 8
max_parallel = 4
timeout_secs = 300

[subagents.types.explore]
model = "claude-haiku-4-5"
max_turns = 4
```

- `enabled` turns the subagent tools on or off.
- `max_turns` caps each child run; per-type overrides are supported under
  `[subagents.types.<name>]`.
- `max_parallel` caps concurrent `parallel_tasks` entries.
- `timeout_secs` cancels a child that runs too long and returns a timeout
  result to the parent.
- Cancelling the parent cancels all active children.

Child token usage and cost are added to the parent turn totals and shown in
the parent's final token/cost footer.

## Events and CLI

- TUI: child text, tool calls, and completion stream into a compact,
  collapsible subagent card (`s` toggles expansion).
- `tipple run`: child lifecycle and tool calls print as `[subagent-1] ...`
  lines on stderr while assistant text continues on stdout.
- App-server (`tipple serve`): emits `subagent/delta`,
  `subagent/tool_start`, `subagent/tool_output`, `subagent/done`, and
  `subagent/error` notifications tagged with `subagentId`.

Run a one-shot prompt directly as a subagent agent type:

```sh
tipple run --subagent explore "summarize the authentication flow"
tipple run --subagent reviewer "review the latest diff"   # custom agents/*.md
```
