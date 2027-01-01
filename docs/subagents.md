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

## Worker pool

`tipple_loop::WorkerPool` fans work out to several subagent workers at once
with per-worker and total token budgets, a structured result schema, and
parent-side cancel and steer controls. Other features (and custom tools) use it
when they need more than `parallel_tasks` gives: budget caps, ordered
structured results, and the ability to stop or redirect a worker mid-run.

```rust
let specs = vec![
    WorkerSpec::new("tests", "run the crate tests and report failures").kind("testgen"),
    WorkerSpec::new("docs", "summarize the public API").budget_tokens(4_000),
];
let budget = PoolBudget::new(2).per_worker_tokens(8_000).total_tokens(12_000);
let (pool, handle) = WorkerPool::new(specs, budget);
let task = tokio::spawn(async move { pool.run(&tool).await });
handle.steer("docs", "focus on the new pool module");
handle.cancel_worker("tests");
let report = task.await.unwrap();
```

- `PoolBudget` caps `max_parallel` workers at once, tokens per worker, and
  tokens for the whole pool. Per-worker caps combine with
  `WorkerSpec::budget_tokens` by taking the smaller value.
- `WorkerPoolHandle` is the parent-side control: `cancel_worker(id)`,
  `cancel_all()`, `steer(id, message)`, and `is_cancelled(id)`. A parent
  `Cancellation` passed via `with_cancel` cancels every worker when it fires.
- A worker that finishes a round picks up queued steer messages as follow-up
  rounds carrying its own history, up to `MAX_STEER_ROUNDS` rounds.
- `run` returns a `PoolReport` whose `results` keep the order of the input
  specs. Each `WorkerResult` carries `id`, `subagent_id`, `status`
  (`completed`, `failed`, `cancelled`, or `budget_exhausted`),
  `final_text`, `error`, `turns`, token counts, `cost_usd`, and how many
  times it was steered. Reports and results serialize to JSON.
- Workers that would start after the total budget is spent are skipped with
  status `budget_exhausted` instead of running.
