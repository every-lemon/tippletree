# Tipple app-server protocol

The Tipple app-server is a JSON-RPC 2.0 server over stdio for editor and IDE integrations. It exposes the same agent loop, providers, tools, sessions, and permissions used by the CLI and TUI without requiring a terminal UI.

## Framing

- Input accepts two framings:
  - Newline-delimited JSON-RPC: one JSON object per line.
  - `Content-Length` framing: a `Content-Length: <bytes>` header followed by a blank line and the JSON body. This is useful for LSP-style clients.
- Output is always newline-delimited JSON-RPC, one JSON object per line.
- Requests have `jsonrpc: "2.0"`, an `id`, a `method`, and optional `params`.
- Responses echo the request `id` and contain either `result` or `error`.
- Notifications have no `id` and carry `method` and `params`.
- Server-to-client requests have an `id` and expect a response.

## Workspace roles

When the configured workspace has `members.toml` entries, the write routes
`session/prompt`, `pr/create`, and `commit/create` require the acting user's
role to be `editor` or `owner` (see
[commands.md](commands.md#workspace-roles)). A viewer or non-member gets a
`-32000` error naming the role the action requires. Workspaces without
members stay single-user, and read-only routes are not role-gated.

## Workspace API tokens

`tipple serve --web` accepts long-lived API tokens scoped to one workspace
directory in addition to the session token it prints. A token is issued,
listed, and revoked over HTTP with the session token in the `Authorization`
header:

```text
POST   /api/workspace-tokens          {"workspace": "/abs/path", "name": "laptop"}
GET    /api/workspace-tokens
DELETE /api/workspace-tokens/<id>
```

`POST` answers `201` with the token (`ttw-…`) exactly once; only its SHA-256
hash is stored, in `<state_dir>/workspace-tokens.json`. A workspace token can
call the same routes as the session token, except the token management routes
themselves, which answer `403`. Every `/api/rpc` call made with a workspace
token has its `cwd` pinned to that workspace: a request without `cwd` gets the
workspace root and a request for a directory outside it answers `403`.

Revoking a token (`DELETE`, or `POST /api/workspace-tokens/revoke` with
`{"id": "<id>"}`) marks it revoked in the store, and the next request that
presents it answers `401`.

## Methods

### `initialize`

Params:

```json
{
  "clientInfo": { "name": "example-editor", "version": "1.0" },
  "capabilities": {}
}
```

Result:

```json
{
  "protocolVersion": "1",
  "serverInfo": { "name": "tipple-server", "version": "0.0.1-beta.1" },
  "capabilities": {
    "tools": true,
    "permissions": true,
    "sessions": true,
    "sessionDiff": true,
    "modelList": true,
    "review": true,
    "diff": true,
    "jobs": true,
    "pullRequests": true,
    "prReview": true,
    "attach": true,
    "live": true,
    "fork": true,
    "ciWatch": true,
    "issues": true,
    "commit": true
  }
}
```

### `session/new`

Creates a persisted session and returns its id. `provider`, `model`, and `agent` are optional.

Params:

```json
{
  "cwd": "/repo",
  "provider": "openai",
  "model": "gpt-5",
  "agent": "general"
}
```

Result:

```json
{
  "sessionId": "abc123",
  "cwd": "/repo",
  "model": "gpt-5",
  "provider": "openai",
  "agent": "general"
}
```

### `session/prompt`

Starts a turn for a session. The request response is sent after the turn finishes, while progress is streamed as notifications. Only one turn can be active at a time.

Params:

```json
{ "sessionId": "abc123", "input": "Fix the failing test", "images": ["shot.png"] }
```

`images` is optional and accepts paths (relative to the session cwd), objects
with `path`, or objects with base64 `data` plus `mediaType`. Images are
persisted by path plus content hash; text-only models drop them with a note.

Result:

```json
{
  "sessionId": "abc123",
  "stopReason": "end_turn",
  "turns": 2,
  "usage": {
    "input_tokens": 120,
    "output_tokens": 40,
    "cache_creation_input_tokens": 0,
    "cache_read_input_tokens": 0
  },
  "costUsd": 0.0012
}
```

### `session/cancel`

Cancels the active turn. The optional `sessionId` is accepted for compatibility with per-session clients. The active `session/prompt` completes with stop reason `cancelled`.

Params:

```json
{ "sessionId": "abc123" }
```

Result:

```json
{ "cancelled": true }
```

### `session/list`

Returns stored sessions, newest first.

Params: `{}`

Result:

```json
{
  "sessions": [
    {
      "id": "abc123",
      "cwd": "/repo",
      "model": "gpt-5",
      "title": "Fix failing test",
      "updatedAt": 1767225600000,
      "messageCount": 4,
      "agentMode": "general",
      "todoCount": 2
    }
  ]
}
```

### `session/diff`

Compares the transcripts of two stored sessions, such as two runs of the same
task. Transcripts are flattened into steps (text, tool call, tool result, and
optionally thinking blocks) and aligned with a longest-common-subsequence
diff; modified steps of the same role and kind pair into `changed` entries.
`includeThinking`, `ignoreWhitespace`, and `onlyChanges` are optional and
default to `false`.

Params:

```json
{
  "left": "abc123",
  "right": "def456",
  "includeThinking": false,
  "ignoreWhitespace": false,
  "onlyChanges": false
}
```

Result:

```json
{
  "left": {
    "id": "abc123",
    "title": "Fix failing test",
    "model": "gpt-5",
    "cwd": "/repo",
    "messages": 4,
    "steps": 6,
    "turns": 2,
    "usage": { "input_tokens": 120, "output_tokens": 40 },
    "costUsd": 0.0012
  },
  "right": { "id": "def456", "messages": 4, "steps": 6, "turns": 2 },
  "summary": {
    "same": 5,
    "changed": 1,
    "removed": 0,
    "added": 0,
    "identical": false
  },
  "entries": [
    {
      "op": "changed",
      "leftIndex": 2,
      "rightIndex": 2,
      "role": "assistant",
      "kind": "tool_call",
      "left": "shell {\"command\":\"cargo test\"}",
      "right": "shell {\"command\":\"cargo test --lib\"}"
    }
  ]
}
```

### `session/live`

Lists sessions currently hosted by this server with pid, host, model,
provider, status (`idle` or `running`), transport (`web` or `stdio`), attach
URL when available, and attached client count.

Result:

```json
{
  "sessions": [
    {
      "session_id": "abc123",
      "pid": 4242,
      "host": "workstation",
      "provider": "openai",
      "model": "gpt-5",
      "status": "idle",
      "transport": "web",
      "url": "http://127.0.0.1:8787",
      "attached_clients": 1
    }
  ]
}
```

### `session/attach`

Attaches another client to a live session (resuming it from the store when it
is not loaded yet). Params carry the session id and optional `client` identity
(`label`, `pid`, `host`). The result returns the session metadata, owner
identity, the transcript snapshot, `lastWriterWins: true`, and the attached
client count. A system note is appended to the session transcript and a
`session/attached` notification is broadcast to the owner.

Params:

```json
{ "sessionId": "abc123", "client": { "label": "attach", "pid": 9001, "host": "workstation" } }
```

### `session/detach`

Detaches a client without stopping the session. Appends a detach note to the
transcript and broadcasts `session/detached`.

Params:

```json
{ "sessionId": "abc123", "client": { "label": "attach", "pid": 9001, "host": "workstation" } }
```

Result:

```json
{ "detached": true, "attachedClients": 0 }
```

### `session/resume`

Loads a saved session into the server and restores its message history, todos, and agent mode.

Params:

```json
{ "sessionId": "abc123" }
```

Result:

```json
{
  "sessionId": "abc123",
  "cwd": "/repo",
  "model": "gpt-5",
  "provider": "openai",
  "agentMode": "general",
  "messageCount": 4,
  "todos": [
    { "id": "1", "content": "inspect failure", "status": "completed" }
  ],
  "usage": {
    "input_tokens": 120,
    "output_tokens": 40,
    "cache_creation_input_tokens": 0,
    "cache_read_input_tokens": 0
  },
  "costUsd": 0.0012
}
```

### `session/fork`

Copies a session into an independent fork up to a user turn. Params carry
`sessionId`, optional `atTurn` (defaults to the current end), and optional
`label`. The result names the parent and the new session, the label, the turn
kept, and the message count; a `session/forked` notification is broadcast. The
parent transcript gets a `fork` custom event.

Params:

```json
{ "sessionId": "abc123", "atTurn": 2, "label": "alt" }
```

Result:

```json
{
  "parentId": "abc123",
  "sessionId": "def456",
  "label": "alt",
  "atTurn": 2,
  "keptMessages": 4
}
```

### `session/forks`

Lists forks whose origin is the given session. Params `{ "sessionId": "abc123" }`;
the result is `{ "sessionId": "abc123", "forks": [ ... ] }` where each fork carries
`id`, `label`, `title`, `originId`, `messageCount`, `updatedAt`, `lastAnswer`,
`changedFiles`, `usage`, and `costUsd`.

### `session/compare`

Compares two sessions side by side. Params `{ "a": "abc123", "b": "def456" }`;
the result is `{ "a": { ... }, "b": { ... } }` with `id`, `label`,
`lastAnswer`, `changedFiles`, `usage`, and `costUsd` for each side.

### `workspace/diff`

Returns the current workspace Git status and diff for the Changes panel.
`sessionId` is optional and chooses that session's cwd.

Params:

```json
{ "sessionId": "abc123" }
```

Result:

```json
{
  "branch": "main",
  "staged": 1,
  "unstaged": 0,
  "untracked": 1,
  "files": [
    { "path": "src/lib.rs", "status": "M ", "staged": true, "unstaged": false, "untracked": false, "diff": "@@ ..." }
  ],
  "patch": "@@ ..."
}
```

### `pr/create`

Runs the auto-PR flow for a session workspace (or an explicit `cwd`): commits
pending changes on a fresh branch when the current branch is the default
branch, pushes, and opens a pull request with a generated description. Never
force-pushes or commits to the default branch. Missing, unauthenticated, or
already-existing PRs are reported in the result and in a `pr/created`
notification instead of failing.

Params:

```json
{
  "sessionId": "abc123",
  "title": "Add cache tests",
  "body": "optional markdown body",
  "base": "main",
  "branch": "feature/cache",
  "draft": false,
  "labels": ["enhancement"],
  "issue": "42",
  "message": "Added for cache tests",
  "verification": ["cargo test --workspace"]
}
```

Result:

```json
{
  "branch": "tipple/add-cache-tests",
  "base": "main",
  "title": "Add cache tests",
  "body": "## Summary\n...",
  "committed": true,
  "pushed": true,
  "url": "https://github.com/acme/demo/pull/7",
  "existing": false,
  "dirty_included": true,
  "instructions": null
}
```

### `pr/narrative`

Builds a pull request narrative from the current branch's diff against `base`
(default `origin/HEAD`, then `main`), with changed files grouped by area,
verification heuristics, risk notes, and a linked issue (from `issue` or an
issue code in the branch name).

```json
{ "id": 1, "method": "pr/narrative", "params": { "sessionId": "abc123", "base": "main", "issue": "TIP-13", "verification": ["cargo test --workspace"] } }
```

Result: the narrative (`title`, `base`, `branch`, `commits`, `files`,
`groups`, `summary`, `verification`, `risks`, `issue`, `body`). Notification:
`pr/narrativeReady` — `{ sessionId, title, files }`.

### `pr/review`

Runs the PR review assistant for a pull request: lists review and issue
comments grouped by file and line, skips configured authors and resolved
threads, and with `apply: true` (or `[pr_review] auto_apply = true`)
applies GitHub suggestion blocks on the current branch, commits, pushes,
replies in-thread, resolves threads, and re-requests review. Never switches
branches or force-pushes.

Params:

```json
{
  "sessionId": "abc123",
  "number": 42,
  "dryRun": true,
  "apply": false,
  "maxComments": 10,
  "repo": "acme/demo"
}
```

Result: the full review report (`number`, `repo`, `headRef`, `groups`,
`applied`, `needsAttention`, `commit`, `pushed`, `requestedReviewers`,
`messages`).

Notifications emitted while the review runs:

- `pr/reviewStarted` — `{ sessionId, number }`
- `pr/reviewItem` — one per grouped comment (`id`, `author`, `path`, `line`,
  `actionable`, `hasSuggestion`, `body`)
- `pr/reviewApplied` — one per applied fix (`commentId`, `path`, `line`,
  `replied`, `resolved`)
- `pr/reviewFinished` — summary counts (`dryRun`, `totalComments`, `ignored`,
  `applied`, `needsAttention`, `pushed`, `requestedReviewers`)

### `ci/watch`

Runs the CI watch loop for a pull request: polls check runs, maps failures to
files and tests, and (unless `fix: false`) attempts fixes up to configured
attempts, emitting progress notifications. Defaults to a single pass
(`once: true`) so clients control polling.

Params:

```json
{
  "sessionId": "abc123",
  "number": 42,
  "once": true,
  "fix": true,
  "maxAttempts": 3,
  "intervalSecs": 30,
  "repo": "acme/demo"
}
```

Result: the CI watch report (`number`, `repo`, `headRef`, `state`, `checks`,
`failing`, `mapped`, `attemptedFixes`, `fixCommits`, `pushed`, `stopsReason`,
`messages`).

Notifications emitted while watching:

- `ci/status` — `{ sessionId, number, state, checks, failing, pending }`
- `ci/failure` — `{ sessionId, number, failing, mapped, logExcerpt }`
- `ci/fix` — `{ sessionId, number, attempt, command, changed, commit, pushed, message }`
- `ci/result` — `{ sessionId, report }`

### `issue/list`, `issue/show`, `issue/create`, `issue/comment`, `issue/close`

Issue tracker operations for GitHub Issues (authenticated `gh` or REST token)
and Linear (API key). `provider`, `repo`, and `state` may override `[issues]`
config.

```json
{ "id": 1, "method": "issue/list", "params": { "query": "parser", "state": "open" } }
{ "id": 2, "method": "issue/show", "params": { "id": "42" } }
{ "id": 3, "method": "issue/create", "params": { "title": "Parser crash", "body": "...", "labels": ["bug"] } }
{ "id": 4, "method": "issue/comment", "params": { "id": "42", "body": "Fixed in #57" } }
{ "id": 5, "method": "issue/close", "params": { "id": "42" } }
```

Notifications: `issue/listed`, `issue/loaded`, `issue/created`,
`issue/commented`, and `issue/closed` carry the issue payload or message so the
web UI can show progress. Missing credentials return a friendly error that
names the env var or config key to set.

### `commit/style`

Learns the repository's commit message style from non-merge history (subject
prefixes, conventional commits, lengths, trailers) and optionally suggests a
subject for given paths.

```json
{ "id": 1, "method": "commit/style", "params": { "sessionId": "abc123", "limit": 200, "paths": ["part/cli/src/lib.rs"] } }
```

Result: `{ style, suggestion }` where `style` carries the analysed counts and
`suggested_template`, and `suggestion` is a subject string when `paths` or
`suggest: true` is provided.

### `commit/scan`, `commit/create`

Secret scan and commit for a session workspace. `commit/scan` scans the staged
diff (or the whole working tree with `include_unstaged: true`). `commit/create`
stages when `stage_all` is set, scans, and commits unless the scan blocks it;
`allow_secrets` and `sign` override `[commit]` config.

```json
{ "id": 1, "method": "commit/scan", "params": {} }
{ "id": 2, "method": "commit/create", "params": { "message": "Fix parser", "stage_all": true } }
```

Result: `{ committed, blocked, hash, message, files, findings, summary }`.
Notifications: `commit/scanned` — `{ sessionId, findings, files }` and
`commit/finished` — `{ sessionId, committed, blocked, hash, message, findings }`.

### `signing/status`, `protection/check`

`signing/status` reports commit signing configuration for a session workspace
(format, signing key, `commit.gpgsign`, tool availability, allowed signers,
readiness, notes). `protection/check` reads GitHub branch protection for the
given branch (default: current branch), returning required checks, required
reviews, admin enforcement, force-push/deletion flags, and notes; it emits a
`protection/checked` notification.

```json
{ "id": 1, "method": "signing/status", "params": { "sessionId": "abc123" } }
{ "id": 2, "method": "protection/check", "params": { "sessionId": "abc123", "branch": "main", "repo": "acme/demo" } }
```

### `models/list`

Lists curated model metadata. An optional `provider` filters the list.

Params:

```json
{ "provider": "openai" }
```

Result:

```json
{
  "models": [
    {
      "id": "gpt-5",
      "provider": "openai",
      "contextWindow": 400000,
      "maxOutputTokens": 128000,
      "inputCostPerMillion": 1.25,
      "outputCostPerMillion": 10.0
    }
  ]
}
```

### `jobs/list`

Lists background jobs from the state-dir registry, newest first, plus one entry
for the active turn when a turn is running.

Result:

```json
{
  "jobs": [
    {
      "id": "job-18e5-1a2b",
      "command": "cargo test --workspace",
      "cwd": "/work/repo",
      "pid": 4210,
      "status": "running",
      "exitCode": null,
      "startedAtMs": 1798000000000,
      "endedAtMs": null,
      "elapsedMs": 1250,
      "logPath": "/state/tippletree/jobs/job-18e5-1a2b.log",
      "running": true
    },
    { "id": "turn-abc123", "sessionId": "abc123", "kind": "turn", "status": "running" }
  ]
}
```

### `jobs/kill`

Stops a running job (SIGTERM to the process group, then SIGKILL).

Params:

```json
{ "id": "job-18e5-1a2b" }
```

Result: `{ "job": { ... } }` with `status: "killed"`.

## Notifications

All turn notifications include `sessionId`.

- `message/delta` — `{ "sessionId": "...", "text": "..." }`
- `message/reset` — `{ "sessionId": "...", "text": "...", "thinking": "..." }` — the provider failed mid-stream and the turn is being retried; consumers drop the streaming text and keep only `text`/`thinking`, the part already committed by earlier auto-continued requests of the same turn
- `reasoning/delta` — `{ "sessionId": "...", "text": "..." }`
- `tool/start` — `{ "sessionId": "...", "id": "call_1", "name": "shell", "input": {} }`
- `tool/update` — `{ "sessionId": "...", "id": "call_1", "name": "shell", "content": "...", "isError": false, "title": "shell" }`
- `tool/end` — `{ "sessionId": "...", "id": "call_1", "name": "shell" }`
- `usage/update` — `{ "sessionId": "...", "turn": 1, "turnUsage": {}, "usage": {}, "costUsd": 0.001 }`
- `turn/complete` — `{ "sessionId": "...", "stopReason": "end_turn", "turns": 2, "usage": {}, "costUsd": 0.0012 }`
- `provider/waiting` — `{ "sessionId": "...", "provider": "anthropic", "reason": "rate limit", "delayMs": 1200 }`
- `turn/error` — `{ "sessionId": "...", "message": "..." }`
- `session/todos` — `{ "sessionId": "...", "items": [] }`
- `subagent/delta` — `{ "sessionId": "...", "subagentId": "subagent-1", "text": "..." }`
- `subagent/tool_start` — `{ "sessionId": "...", "subagentId": "subagent-1", "id": "call_1", "name": "read", "input": {} }`
- `subagent/tool_output` — `{ "sessionId": "...", "subagentId": "subagent-1", "id": "call_1", "name": "read", "content": "...", "isError": false }`
- `subagent/done` — `{ "sessionId": "...", "subagentId": "subagent-1", "stopReason": "EndTurn", "turns": 1, "usage": {}, "costUsd": 0.001 }`
- `subagent/error` — `{ "sessionId": "...", "subagentId": "subagent-1", "message": "..." }`
- `budget/warning` / `budget/exceeded` — `{ "sessionId": "...", "scope": "session", "spentUsd": 0.8, "capUsd": 1.0 }`
- `context/compacted` — `{ "sessionId": "...", "savedTokens": 1200 }`
- `context/update` — `{ "sessionId": "...", "usedTokens": 12000, "windowTokens": 200000 }`
- `jobs/update` — `{ "jobs": [ ... ] }` (not session-scoped; sent on `initialize` when jobs exist, after `background_jobs` tool calls, on turn completion, and while idle whenever job state changes)
- `safeguard/blocked` — `{ "sessionId": "...", "rule": "...", "category": "...", "message": "...", "decision": "block"|"confirm", "tool": "shell"|null }` emitted when Safeguard blocks a prompt or tool call, or when an authorized-mode confirmation is denied. Authorized-mode confirmations arrive through the normal `permission/request` flow with `tool: "safeguard"`.
- `second_opinion/started` — `{ "sessionId": "...", "provider": "anthropic", "model": "claude-sonnet-4-5" }`
- `second_opinion/report` — `{ "sessionId": "...", "report": { "summary": "...", "findings": [], "blocking": false } }`
- `second_opinion/warning` — `{ "sessionId": "...", "message": "reviewer timed out; trying next route" }`
- `second_opinion/resolved` — `{ "sessionId": "...", "resolution": { "decision": "resolved" } }`
- `session/attached` — `{ "sessionId": "...", "client": {}, "owner": { "pid": 1, "host": "..." }, "attachedClients": 1 }`
- `session/detached` — `{ "sessionId": "...", "client": {}, "attachedClients": 0 }`
- `session/writer` — `{ "sessionId": "...", "writer": "attach", "previous": "owner" }` when a different client's prompt takes over the session (last writer wins, with a transcript note)
- `session/forked` — `{ "parentId": "...", "childId": "...", "label": "alt", "atTurn": 2, "keptMessages": 4 }`
- `approval/pending`, `approval/pushed`, `approval/resolved` — web-bridge approval relay events for forwarded (`apr-N`) approvals, including the approval URL and resolution source; see [web-ui.md](web-ui.md#approval-forwarding-to-a-phone)

When a report has blocking findings the server sends a
`second_opinion/request` JSON-RPC request with `requestId` and `report`, waits
for a response, then emits `second_opinion/resolved`, `turn/complete`, and the
original `session/prompt` result. Clients answer with
`{ "decision": "resolved" }` or
`{ "decision": "override", "reason": "..." }`.

The `tipple serve --web` HTTP bridge streams these messages over SSE at
`GET /api/events` and accepts JSON-RPC at `POST /api/rpc`; see
[web-ui.md](web-ui.md).

## Review mode

When `[review].enabled = true` and `auto_approve = false`, `write` and `edit`
changes send a `review/request` before landing. The client answers with hunk
choices (`Approve`, `Reject`, or `Edit`) and an overall `accepted` flag.

```json
{
  "jsonrpc": "2.0",
  "id": "review-1",
  "method": "review/request",
  "params": {
    "requestId": "review-1",
    "change": {
      "tool": "write",
      "path": "a.txt",
      "full_path": "/repo/a.txt",
      "old_content": "a\n",
      "new_content": "b\n",
      "hunks": [{ "old_start": 0, "new_start": 0, "old_lines": ["a"], "new_lines": ["b"] }]
    }
  }
}
```

Response:

```json
{
  "jsonrpc": "2.0",
  "id": "review-1",
  "result": { "accepted": true, "choices": ["Approve"] }
}
```

## Permission approval

When a tool requires approval, the server sends a request to the client:

```json
{
  "jsonrpc": "2.0",
  "id": "perm-1",
  "method": "permission/request",
  "params": {
    "requestId": "perm-1",
    "tool": "write",
    "input": { "path": "src/main.rs", "content": "..." }
  }
}
```

The client responds with one of:

```json
{ "jsonrpc": "2.0", "id": "perm-1", "result": "allow_once" }
{ "jsonrpc": "2.0", "id": "perm-1", "result": "always" }
{ "jsonrpc": "2.0", "id": "perm-1", "result": "deny" }
```

`"always"` allows the tool for the remainder of the server process. A denial returns an error tool result to the model.

When several write/exec calls ask for approval at the same time, the server
groups them into one `permission/batchRequest` with per-item request ids:

```json
{
  "jsonrpc": "2.0",
  "id": "batch-2",
  "method": "permission/batchRequest",
  "params": {
    "requestId": "batch-2",
    "requests": [
      { "requestId": "perm-1", "tool": "write", "input": { "path": "a.rs" } },
      { "requestId": "perm-2", "tool": "shell", "input": { "command": "cargo test" } }
    ]
  }
}
```

The client answers once with per-item decisions (missing items default to deny):

```json
{ "jsonrpc": "2.0", "id": "batch-2", "result": { "decisions": { "perm-1": "allow_once", "perm-2": "deny" } } }
```

## Errors

JSON-RPC error objects use standard codes:

- `-32700` parse error
- `-32600` invalid request (a JSON value that is not a request object with a `method`, and not a response)
- `-32601` method not found
- `-32602` invalid params
- `-32000` server/turn error
- `-32001` provider error
- `-32004` session not found

## Example transcript

```text
-> {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"editor"}}}
<- {"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"1","serverInfo":{"name":"tipple-server","version":"0.0.1-beta.1"},"capabilities":{"tools":true,"permissions":true,"sessions":true,"sessionDiff":true,"modelList":true,"review":true,"diff":true,"jobs":true,"pullRequests":true,"prReview":true,"attach":true,"live":true,"fork":true,"ciWatch":true,"issues":true,"commit":true}}}
-> {"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/repo","model":"gpt-5"}}
<- {"jsonrpc":"2.0","id":2,"result":{"sessionId":"abc123","cwd":"/repo","model":"gpt-5","provider":"openai","agent":"general"}}
-> {"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"abc123","input":"Run the tests"}}
<- {"jsonrpc":"2.0","method":"reasoning/delta","params":{"sessionId":"abc123","text":"Checking the test command"}}
<- {"jsonrpc":"2.0","method":"message/delta","params":{"sessionId":"abc123","text":"I'll run "}}
<- {"jsonrpc":"2.0","method":"tool/start","params":{"sessionId":"abc123","id":"call_1","name":"shell","input":{"command":"cargo test"}}}
<- {"jsonrpc":"2.0","id":"perm-1","method":"permission/request","params":{"requestId":"perm-1","tool":"shell","input":{"command":"cargo test"}}}
-> {"jsonrpc":"2.0","id":"perm-1","result":"allow_once"}
<- {"jsonrpc":"2.0","method":"tool/update","params":{"sessionId":"abc123","id":"call_1","name":"shell","content":"test result: ok","isError":false,"title":"shell"}}
<- {"jsonrpc":"2.0","method":"tool/end","params":{"sessionId":"abc123","id":"call_1","name":"shell"}}
<- {"jsonrpc":"2.0","method":"usage/update","params":{"sessionId":"abc123","turn":1,"turnUsage":{"input_tokens":80,"output_tokens":20,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"usage":{"input_tokens":80,"output_tokens":20,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"costUsd":0.0005}}
<- {"jsonrpc":"2.0","method":"turn/complete","params":{"sessionId":"abc123","stopReason":"end_turn","turns":1,"usage":{"input_tokens":80,"output_tokens":20,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"costUsd":0.0005}}
<- {"jsonrpc":"2.0","id":3,"result":{"sessionId":"abc123","stopReason":"end_turn","turns":1,"usage":{"input_tokens":80,"output_tokens":20,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"costUsd":0.0005}}
```
