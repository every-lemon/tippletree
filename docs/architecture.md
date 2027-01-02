# Architecture

Tipple is a pure-Rust workspace under `part/` with a strict dependency
direction: lower layers never depend on higher ones. Surface crates
(`cli`, `tui`, `updater`) sit on top of the core engine and are not required
by any core crate.

```
core, config
   ├── sandbox
   ├── provider
   ├── session
   └── tools        (config, sandbox, provider)
          └── loop (config, provider, tools, sandbox, session)
                 └── cli, tui, server
jobs (config)
updater (standalone)
```

## Crates

- **`part/core`** — shared foundation types and version helpers.
- **`part/config`** — TOML config load/save, permissions, paths, project
  context loading (`ContextLoader` / `TIPPLE.md` hierarchy), custom agent
  definitions, slash-command templates, YAML frontmatter parsing, and the
  `[hooks]` config section.
- **`part/sandbox`** — workspace path checks, command/argument permission
  resolution, scrubbed environment, resource limits, web URL policy, and
  dangerous-shell command blocking.
- **`part/provider`** — provider trait and streaming decode, typed
  `ProviderError` classification, retry middleware (`RetryingProvider` with
  exponential backoff, jitter, `Retry-After`), image content encoding, and
  model catalog metadata.
- **`part/tools`** — `Tool` trait, `ToolRegistry`, permission gating, MCP client
  integration, todo state, checkpoint store, and built-in tools.
- **`part/loop`** — `AgentLoop`, event stream, compaction, lifecycle hooks,
  subagent tool, git context snapshots, model fallback, auto-continue, and
  session title generation.
- **`part/jobs`** — background job registry: detached shell processes that
  outlive a turn, file-per-job records plus output logs under the state dir,
  status reconciliation, output tailing, wait, and process-group kill.
- **`part/session`** — JSONL session store, resume/fork, usage and cost
  persistence, compaction snapshots, image references, titles, and custom
  events.
- **`part/updater`** — release checks, staged binary verification, and update
  apply/re-exec flow.
- **`part/cli`** — `tipple` command (non-interactive runs, session commands,
  auth/config commands, JSON event output).
- **`part/term`** — Tipple's terminal layer: cell buffers, diff rendering,
  layout splitter, styles, input parsing, widgets, and terminal enter/restore.
  It owns terminal output and the render lifecycle for the TUI.
- **`part/tui`** — interactive terminal interface built on the loop events and
  session store. Its draw-state layer composes every screen from `tipple-term`
  widgets and layout splits, without a third-party terminal UI framework;
  `crossterm` remains only as the input event backend.

## Agent loop and event flow

`AgentLoop::run` builds the effective system prompt from an explicit system
prompt or the default prompt, then appends project/global context, a git
snapshot when the workspace is a repo, and hook context. Each turn:

1. Emits `TurnStarted`.
2. Streams provider events (`TextDelta`, `ReasoningDelta`, tool-call deltas,
   `Usage`) and emits matching `AgentEvent`s.
3. If the model stops with `max_tokens` and no tool calls, auto-continues with
   a short "continue" request, stitching text into the same assistant message
   and emitting `AutoContinue` up to `auto_continue_max`.
4. If a provider error is retryable or a context overflow occurs, either
   compacts and retries once or switches to the next fallback model with
   `ModelFallback`. When the failed stream had already emitted text, an
   `StreamReset` carrying the text stitched by earlier requests of the turn is
   sent first so consumers drop only the abandoned partial text.
5. Runs `pre_tool_use` hooks, captures file checkpoints for mutating tools,
   executes up to four read-only tool calls concurrently when the turn has no
   mutating calls, otherwise runs calls sequentially, runs `post_tool_use`
   hooks, and feeds tool results back as messages.
6. Emits `ToolStart`, `ToolOutput`, `ToolEnd`, `TodoUpdated`, usage updates,
   and finally `Done`.

When a tool result or provider stream fails, the loop classifies the failure
and walks the failure ladder for its class (see `docs/failure-triage.md`):
each rung appends a short `[failure ladder]` guidance note and retries, the
next clean turn records the rung that resolved it as a session
`failure_ladder` event and a `FailureLadder` event, and an exhausted ladder
escalates and stops the run.

`ModelFallback`, `AutoContinue`, `Compacted`, `SubagentEvent`, `TodoUpdated`,
`FailureLadder`, and `PermissionRequired` are part of the public event stream
consumed by CLI and TUI adapters.

When a run stops at `max_turns`, or when a provider error switches the loop to
a fallback model, the loop appends a short system handoff note to the session
and the running history: the reason (turn limit or model switch), the original
goal, the last tool result or assistant step, and any open todos. The next turn
or the next model therefore starts with the state it needs instead of replaying
the work from scratch.

## Providers

Adapters implement `Provider::stream_chat` and `list_models`:

- Anthropic (`/v1/messages`, SSE)
- OpenAI-compatible clients: OpenAI, OpenRouter, Groq, DeepSeek, xAI, Mistral,
  Together, Gemini OpenAI endpoint, Azure, and local Ollama
- Gemini native API
- AWS Bedrock (signed requests, event stream)
- GitHub Copilot

Registry adapters are wrapped in `RetryingProvider`. `ProviderError` exposes
auth, rate-limit, context-overflow, network, and protocol categories, with legacy
status/HTTP/parse errors normalized. Image blocks are encoded as Anthropic
base64 sources, OpenAI `image_url` data URLs, Gemini `inlineData`, or Bedrock
image blocks.

## Tools

Built-in tools registered in `ToolRegistry`:

- Files: `read`, `read_image`, `write`, `edit`, `apply_patch`, and `patch`
  (review-first, conflict-checked, atomic multi-file unified diffs; see
  [patch.md](patch.md))
- Search: `glob`, `grep`, `code_search` (tree-sitter symbol index with ranked search over symbols, paths, and contents, cached and rebuilt incrementally)
- Execution: `shell`, `kernel` (long-lived python/node/ruby sessions with persistent state, timeouts, restart, and close)
- Data: `sql` (SQLite via python3, PostgreSQL via `psql`, MySQL via `mysql`) and `csv` (summaries, previews, filters, sorting)
- Data: `notebook` (read and execute Jupyter `.ipynb` cells with the local `python3`, writing captured outputs back)
- Web: `web_fetch`, `browser` (headless Chromium/Chrome over the DevTools protocol: navigate, click, type, evaluate, text, wait, viewport, screenshots), `screenshot_compare` (pixel diff between two PNG screenshots with a threshold)
- Web: `web_fetch`, `docs_lookup` (std/crate documentation pages and project docs with citations)
- HTTP API calls: `http_request` (method, URL, query, headers, JSON/form/text body, secret-referenced auth, capped response) — see [http-client.md](http-client.md)
- Git: `git_status`, `git_diff`, `git_log`, `git_blame`, `git_branch`, `git_stage`, `git_commit`, `git_stash`, `git_reset`, `git_tag`, `git_remote`, `git_sync`, `git_merge`, `git_rebase`, `git_worktree`, and `git_pr`
- Rust: `rust_project`, `rust_check`, `cargo_task`, `rust_fix`, and `rust_lsp` (rust-analyzer diagnostics, hover, definition, and document symbols)
- Language servers: `lsp` (generic LSP client for TypeScript, Python, Go, and Rust servers with diagnostics, hover, definition, and document symbols; edited non-Rust files get LSP diagnostics appended to the tool result)
- Packages: `package_projects`, `package_add`, and `package_remove` for cargo, npm, pnpm, yarn, uv, and pip with lockfile snapshots and rollback
- Testing: `test_run` (cargo, go, vitest, jest, npm, pytest detection with structured failure parsing)
- Planning: `todo` (tasks with optional `depends_on` ids, returned in
  dependency order with ready and blocked markers) and `plan` (create a
  dependency-ordered plan, list the tasks whose prerequisites are done); see
  [planning.md](planning.md)
- Build loop: `fix_build` (build check plus auto-fixer loop with progress detection)
- Runtimes: `runtime_detect` (nvm, pyenv, uv, rustup, mise detection with project-version resolution and PATH wiring)
- Bootstrap: `toolchain_bootstrap` (missing rust/node/python/go detection with confirmed installers)
- Output: `tool_output` (reads, searches, and lists stored copies of tool
  results the loop compressed because they exceeded the `[tools.tool_output]`
  character budget; see [tool-output.md](tool-output.md))
- Delegation: `task` (subagents, registered by the loop)
- MCP tools loaded dynamically from configured servers

Permissions resolve through sandbox rules and config, with per-tool defaults.
`apply_patch` and `todo` default to allow, `web_fetch` defaults to ask, and
mutating tools capture checkpoints before execution.

## Sessions

Tool results larger than the `[tools.tool_output]` budget are saved under the
`tool-output` state directory and replaced by a head/tail summary carrying the
stored id, so the model can page the original back in through `tool_output`
without the full text occupying context.

Sessions live as JSONL files under the state directory, one record per line.

| Line | Contents |
| --- | --- |
| `meta` | header: `id`, `created_at`, `cwd`, `model`, optional `parent_id`, `title`, `origin_id`, `label`, and the schema `version` |
| `message` | `ts` and one chat `message` |
| `usage` | `ts`, provider `usage` totals, and optional `cost_usd` |
| `custom` | `ts`, an event `name` (titles, tags, pins, folders, bookmarks, compaction snapshots), and its `data` |
| `todos` / `agent_mode` | `ts` plus the todo list or agent mode |

The `version` field records the file schema (current 2, `SESSION_SCHEMA_VERSION`);
a header without the field reads as version 1 and is exposed as
`SessionState.schema_version`. Opening an older file upgrades it in memory and
rewrites its header atomically to the current version, and a file that cannot be
rewritten still loads. A lossless compaction pass (`tipple sessions compact <id>
--write`) rewrites a file to drop records superseded by the last compaction
snapshot, replacing the superseded messages with that snapshot and keeping the
last usage line, and the reloaded state matches before and after.

The store supports create, load/resume, delete, list summaries, child sessions
for subagents, image reference persistence with bounded inline data, and title
updates. Writers (append, compact, rewind, truncate, and the header migration on
load) serialize on an advisory lock held on `<session>.jsonl.lock`, so a rewrite
cannot overwrite an append that lands while it runs. File
checkpoints are stored per session under the checkpoints state directory and
undo operations append a `checkpoint_revert` session event. Rewinding to an
earlier turn truncates the transcript to that turn, reverts every checkpoint
captured after it, and appends a `session_rewind` session event. Interrupted turns
are detected from the trailing messages (unanswered user prompt, unresolved
tool calls, or unanswered tool results) and repaired before a resumed turn
continues from the exact persisted message.

## Sandbox

The sandbox canonicalizes workspace paths, enforces read/write modes and
symlink checks, resolves permission rules, scrubs secrets from child
environments, applies resource limits, blocks dangerous shell programs and
tokens, and enforces `WebPolicy` checks that prevent `web_fetch` from reaching
local/private hosts. Subagents receive a restricted sandbox view where `ask`
rules degrade to `deny`.

## Hooks

`[hooks]` entries configure commands for `session_start`,
`user_prompt_submit`, `pre_tool_use`, `post_tool_use`, and `agent_stop`.
Hooks run through `bash` in the sandbox workspace with a scrubbed environment and
JSON stdin payload. JSON stdout can allow or deny a tool call, replace tool
arguments, or add context for the next prompt. Failures deny `pre_tool_use` and
warn-continue elsewhere; malformed or timed-out hooks never crash the loop.

## Context, agents, and commands

- `ContextLoader` collects `~/.config/tippletree/TIPPLE.md` and root-to-leaf
  project `TIPPLE.md` files (falling back to legacy `TIPPLETREE.md` and
  `AGENTS.md` when absent) plus an optional config system prompt, and reports
  what was included.
- Custom agents load from `~/.config/tippletree/agents/*.md` and
  `.tippletree/agents/*.md` with frontmatter for description, model, tools,
  permissions, and mode; project files override global files.
- Command templates load from `.tippletree/commands/*.md` and the global
  command directory; `CommandResolver` expands `/<name> <args>` with
  `$ARGUMENTS` and `$1..$9` placeholders.

## Compaction and subagents

Compaction resolves the active model's context window from the catalog
(including versioned and fallback models), tracks live prompt usage from
provider responses, summarizes older turns with a dedicated prompt, replaces
them with a summary message, and persists a compaction snapshot that restores
as the checkpoint on resume. Context-overflow errors force immediate
compaction and retry once, and manual `/compact` shares the same path. Subagents run isolated child loops with their own
sandbox view, optional tool allowlists and permission overrides, and forward
their events to the parent as `SubagentEvent` wrappers.

Model routing resolves a role (planner, coder, summariser, or subagent) to an
ordered route chain containing provider, model, and reasoning effort. The
planner role drives plan mode, coder drives ordinary turns, the summariser
drives compaction, and subagents default to the subagent role with optional
per-tool overrides. Role routes fall back on rate limits, provider failures,
timeouts, and context overflow with a short backoff and a transcript event;
authentication errors stop and surface the failure instead of switching
models. Unset roles use the session model, and the cost-aware summariser
default can choose the cheapest configured capable model for expensive
session models.

## Update flow

The updater checks the configured release source, compares versions, downloads
and stages the new binary under the state updates directory, verifies the staged
binary, then applies it and re-execs via the apply/verify flags. The TUI and CLI
expose update commands while the core loop remains independent of update state.

## Source layout

Reference upstreams are vendored read-only under `source/` and are excluded
from the Cargo workspace:

| Folder | Upstream | License |
| --- | --- | --- |
| `source/opencode` | anomalyco/opencode | MIT |
| `source/codex` | openai/codex | Apache-2.0 (with NOTICE) |
| `source/openclaw` | openclaw/openclaw | MIT |
| `source/jcode` | 1jehuang/jcode | MIT |

These trees are never edited in place. See
[`THIRD-PARTY-NOTICES.md`](../THIRD-PARTY-NOTICES.md) and
[`docs/port-map.md`](port-map.md).
