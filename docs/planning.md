# Todo graph and planning

The `todo` and `plan` tools share one task list. Tasks can depend on each
other, so the list is a small dependency graph rather than a flat checklist:
the tools order it topologically and report which tasks are ready to start
and which are still blocked.

## Task dependencies

Every todo item has an `id`, `content`, `status` (`pending`, `in_progress`,
`completed`), and an optional `depends_on` list of ids that must be completed
first.

```json
{"todos": [
  {"id": "impl", "content": "implement the parser", "status": "in_progress"},
  {"id": "tests", "content": "write parser tests", "depends_on": ["impl"]},
  {"id": "docs", "content": "document the parser", "depends_on": ["tests"]}
]}
```

The `todo` tool returns the items in dependency order with dependency and
readiness annotations:

```
impl [in_progress] implement the parser
tests [pending] write parser tests (depends on: impl)
docs [pending] document the parser (depends on: tests)
Ready: impl
Blocked: tests (waiting on impl)
Blocked: docs (waiting on tests)
```

A `depends_on` entry that names an unknown id, a task that depends on itself,
or a cycle is rejected with an error and the previous list is left untouched.

## `plan` tool

The `plan` tool (default permission `allow`) creates and inspects the same
graph through three actions:

| Action | Input | Result |
| --- | --- | --- |
| `create` (default `show`) | `tasks`: items with `id`, `content`, and `after` (ids that must finish first) | replaces the task list, returns the ordered plan plus the ready tasks |
| `next` | — | lists the tasks whose dependencies are all completed |
| `show` | — | the current plan with ready and blocked markers |

Task ids default to their 1-based position when omitted, and `depends_on` is
accepted as an alias for `after`.

```json
{"action": "create", "tasks": [
  {"id": "impl", "content": "implement the parser"},
  {"id": "tests", "content": "write parser tests", "after": ["impl"]},
  {"id": "docs", "content": "document the parser", "after": ["tests"]}
]}
{"action": "next"}
```

A `create` response appends the ready tasks:

```
next tasks:
impl: implement the parser
```

When every dependency of the remaining tasks is still open, `next` reports
`no ready tasks: N task(s) are waiting on dependencies`. When all tasks are
completed it reports `no ready tasks: every task is completed`.

## Sessions and the TUI

Todo items, including their dependencies, are persisted with the session's
`todos` event and restored into the shared list on resume, so a plan survives
restarts; the TUI side panel's Todo tab lists the same tasks (text and
completion only, dependencies stay in the shared list and the session event).
The handoff note the loop writes on a turn limit or model switch lists the
open todos, which keeps the remaining dependency-ordered work visible to the
next turn.
