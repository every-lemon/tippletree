# Tipple Web UI

`tipple serve --web` starts the same Tipple app-server used by the TUI and
editor integrations, and serves an embedded browser client from the same
single binary. There is no npm build step, no external CDN, and no separate
runtime server.

```sh
tipple serve --web
tipple serve --web --port 8790 --model gpt-5
tipple --demo serve --web --port 0
```

The command prints a URL such as:

```text
Tipple Web UI: http://127.0.0.1:8787/ui?token=4f2c…
```

Open it in a browser and the client stores the token for that browser, strips
it from the address bar, and keeps all API and event calls authenticated.

## Flags

| Flag | Default | Meaning |
| --- | --- | --- |
| `--web` | off | Serve the browser UI over HTTP instead of stdio JSON-RPC |
| `--host <addr>` | `127.0.0.1` | Bind address for the web server |
| `--port <port>` | `8787` | Listen port; `0` chooses a free port |
| `--token <token>` | generated | Fixed access token instead of a per-process random token |
| `--model`, `--provider`, `--agent` | config defaults | Defaults for new sessions |
| `--cwd <dir>` (global) | current directory | Workspace root used by new sessions; pass before `serve` (`tipple --cwd /repo serve --web`) |

`tipple serve` without `--web` keeps the existing stdin/stdout JSON-RPC
transport for editors and IDEs.

## Screens and behaviour

- **Sessions** — list saved sessions, resume one, or start a new session.
- **Transcript** — streams `message/delta`, `reasoning/delta`, tool rows,
  usage updates, and turn completion/completion errors over SSE. A
  `message/reset` replaces the streaming bubble with the text the turn had
  already committed, dropping the partial text of an attempt that failed
  mid-stream before the retry is streamed. Tool output
  is collapsible and rendered with `textContent`, never `innerHTML`.
- **Composer** — Enter sends, Shift+Enter inserts a newline, and image
  attachments are sent as base64 data to the existing `session/prompt`
  method.
- **Approvals** — `permission/request` opens a modal with Approve once,
  Always allow, and Deny; the response is relayed to the same app-server
  approval gate used by the TUI. Concurrent requests arrive as one
  `permission/batchRequest` and open a per-item modal whose decisions are
  posted together as `{"decisions": {...}}`. The Approvals panel
  (Ctrl+Shift+A) lists all forwarded approvals queued across sessions from
  `GET /api/approvals`, with inline **Approve once** and **Deny** buttons
  that post to `POST /api/approval`; pending and resolved SSE events update
  the list live.
- **Review mode** — when `[review].enabled = true` and `auto_approve = false`,
  `write` and `edit` changes arrive as `review/request` events with hunk
  approve/reject controls before the change lands.
- **Changes** — shows the current workspace Git status and a readable diff,
  fetched through `workspace/diff`.
- **Jobs** — shows active turns and subagent activity from `jobs/list`, plus
  live subagent events.
- **Status bar** — streaming state, model/provider, token usage, cost, and
  session id.

Keyboard shortcuts: `Enter` sends, `Shift+Enter` newlines, `Ctrl+B` toggles
the sessions sidebar, `Ctrl+Shift+D` opens Changes, `Ctrl+Shift+J` opens Jobs,
`Ctrl+Shift+A` opens Approvals, and `Esc` closes overlays. The layout works from 420 px wide upward and uses
the Tipple palette: Ink (`#0D1F1A`), Snow (`#EAF4EE`), Canopy Green
(`#1F7A4C`), and Deep Canopy (`#14523B`).

## HTTP bridge and authentication

The browser client reuses the app-server protocol rather than introducing a
second transport. The HTTP layer translates browser calls into JSON-RPC
messages on the same stdio/duplex framing and exposes:

| Route | Auth | Purpose |
| --- | --- | --- |
| `GET /ui` | public shell | Serve the embedded client; login page when no token is stored |
| `GET /` | public | Redirect to `/ui` |
| `POST /api/login` | token in body | Validate a token and set an HttpOnly `tipple_token` cookie |
| `GET /api/health` | required | Name, version, and default provider/model snapshot, without the live job and task counts that `GET /api/status` adds |
| `POST /api/rpc` | required | Send one JSON-RPC request/response through the app-server; a body that is not a JSON object returns `400` |
| `GET /api/events` | required | SSE stream of app-server notifications and server-to-client requests |
| `POST /api/permission` | required | Answer a `permission/request` with `allow_once`, `always`, or `deny`, or a `permission/batchRequest` with `{"id": "batch-N", "result": {"decisions": {"perm-1": "allow_once"}}}`; a missing `id` returns `400` |
| `GET /approve` | public shell | Serve the mobile approval page (`?id=<approvalId>&token=<token>`) |
| `GET /api/approval?id=<id>` | required | Read one forwarded approval (`approvalId`, `tool`, `input`, `status`, `decision`, `url`) |
| `POST /api/approval` | required | Approve or deny a forwarded approval with `{"id", "decision"}`; unknown decisions return `400`, already-answered approvals `409` |
| `GET /api/approvals` | required | List pending forwarded approvals |
| `POST /api/review` | required | Answer a `review/request` with hunk choices |
| `POST /api/second_opinion` | required | Answer a `second_opinion/request` with `{"id", "decision": "resolved"}` or `{"id", "decision": "override", "reason"}`; a missing `id`, any other decision, or an empty override reason returns `400` |
| `POST /api/prompt` | required | Convenience prompt submission through `session/prompt` |
| `GET /api/status` | required | Server version, default model/provider, active jobs, and task counts |
| `GET /metrics` | required | Prometheus text metrics for task counts, task latency, terminal outcomes, and token usage |
| `POST /tasks` | required | Queue a headless task with `{"prompt", "cwd"}`; returns `202` with a `queued` task record |
| `GET /tasks` | required | List queued and finished headless tasks |
| `GET /tasks/<id>` | required | Read one task: `status`, `sessionId`, `result`, or `error` |
| `DELETE /tasks/<id>` | required | Cancel a queued or running task (`409` once it is finished) |
| `GET /tasks/<id>/events` | required | SSE stream of that task's session events, with `Last-Event-ID` replay |

Tokens are accepted from `Authorization: Bearer <token>`,
`X-Tipple-Token`, the `token` query parameter (used by `EventSource`), or the
`tipple_token` cookie. API calls without a valid token receive `401`. Model
output, tool output, paths, and diffs are written with DOM text nodes; the
client never injects model output through `innerHTML`.

Every request must arrive with a `Host` for the address it connected to: on a
loopback connection a loopback name for the server's port (`127.0.0.1`,
`localhost`, or `[::1]`), and on any other connection the literal
`<ip>:<port>` it was accepted on. If it carries an `Origin` header, that origin
must be the same origin as the connection (the matching loopback origin, or
`http://<ip>:<port>` for a non-loopback connection). Anything else is refused
with `403` `host not allowed` or `origin not allowed`, so a page served from
another site cannot drive the API even though it can reach the port, and no
route answers with `Access-Control-Allow-Origin`.

### Prometheus metrics

`GET /metrics` serves Prometheus text exposition format (authenticated like the
other API routes, e.g. `Authorization: Bearer <token>`). It reports current
headless task counts (`tipple_tasks{status=...}`), terminal outcome counters
(`tipple_tasks_finished_total{status=...}`), task latency summary
(`tipple_task_latency_seconds_sum` / `_count`) measured from worker start to
terminal state, and token counters (`tipple_task_tokens_total{direction=...}`)
from completed task usage.

### Headless tasks

`POST /tasks` turns `tipple serve --web` into a small HTTP job service for
callers without a browser. Tasks run FIFO with one concurrent worker: each
creates a fresh session and sends its `prompt` through the app-server, updating
the record from `queued` to `running` to `completed`, `failed`, or `canceled`.
Prompts over 64 KiB are rejected with `413`, and up to 32 tasks may wait in the
queue before `POST /tasks` returns `429` with `{"code":"task_queue_full","maxQueued":32,...}`.
A slot frees as soon as a waiting task starts, completes, fails, or is
canceled. An optional `cwd` must resolve to an
existing directory inside the server's working directory; paths outside the
workspace are rejected with `400`. The same confinement applies to any `cwd`
parameter sent through `POST /api/rpc` (for example `session/new`,
`commit/scan`, `pr/create`, or `issue/list`), so web clients cannot open a
session or run a repository operation in a directory outside the workspace. If
a queued task's `cwd` is deleted before the worker starts it, the task is marked
`failed` with a "cwd is no longer available" error instead of running in a
missing directory. `DELETE /tasks/<id>` cancels a queued
task immediately (the worker skips it), or interrupts a running task by sending
`session/cancel` to its session and marking it `canceled` once the turn stops;
finished tasks return `409`. Clients can poll `GET /tasks/<id>` or follow
`GET /tasks/<id>/events`, which filters the shared event stream to the task's
session and replays missed events. Without `Last-Event-ID` the task stream
replays its full history from the start, so connecting after completion still
returns every event. The stream closes once the task reaches `completed`,
`failed`, or `canceled` (promptly after `DELETE` on a running task); if no
terminal app-server event was seen, it emits a final `task/complete` event with
the task id, status, and error before closing. `GET /api/status`
reports `tasks` counts by state. Finished task records are pruned to the 128
most recent terminal entries as new tasks arrive, so `GET /tasks` and memory
stay bounded on a long-running server; waiting and running tasks are never
pruned. The server binds to `127.0.0.1` by default and every `/tasks` route
requires a bearer token, so exposing it beyond localhost follows the same rules
as the UI.

On `Ctrl-C` (or when the `WebHandle` shuts down), the server stops accepting
connections and cancels all headless work: queued tasks are marked `canceled`,
a running task receives `session/cancel`, and shutdown waits briefly for the
turn to stop before forcing any remaining running task to `canceled`. While
shutdown is in progress, `POST /tasks` is rejected with `503` ("server is
shutting down") instead of accepting work that would be dropped.

Pending tasks are journaled to `<state dir>/headless-tasks.json` while `queued`
or `running`; the journal is rewritten only on task state transitions (enqueue,
cancel, and terminal outcomes), not on streamed events. If the server stops
before they finish (for example a crash or `SIGKILL`), the next startup loads
that journal, marks interrupted (`queued`/`running`) tasks `failed` with
"server restarted before the task finished", logs how many were recovered, and
clears the journal. Records already `canceled` in the journal stay canceled and
are never re-enqueued. Completed, failed, and canceled tasks are not persisted
across restarts.

## Approval forwarding to a phone

Every `permission/request` that reaches the web server is also registered as a
forwarded approval with its own short id (`apr-N`) and an approval URL built
from the server address (or `[approval_push] public_url`). Each item of a
batched `permission/batchRequest` is registered the same way with its own
short id and link, and answering one item resolves only that item in the
batch. The desktop client keeps working as before and its approval modal now
shows the phone link and the push status; the app-server approval gate accepts
an answer from either client, whichever arrives first.

When `[approval_push] enabled = true` and `url` is set, each forwarded
approval triggers a push so the phone can answer without a terminal:

- `provider = "ntfy"` POSTs the approval preview and link to an ntfy topic with
  `Title`, `Click` (the approval page), `Actions` (a view button), `Priority`,
  and `Tags` headers.
- `provider = "json"` POSTs `{type, approvalId, requestId, tool, input,
  sessionId, createdAt, expiresAt, url}` as `application/json` to a generic
  webhook.

Opening the link on the phone renders `/approve`, a small mobile page that
fetches the pending approval through `/api/approval` and offers **Approve
once**, **Always allow**, and **Deny**. The response is relayed to the same
app-server approval gate, so the waiting tool call continues immediately, the
desktop modal closes, and the tool output gains an `approval answered from
phone` note (`approval answered from the web client` when the browser client
answered, `approval expired and was denied` for an expiry). SSE events
`approval/pending`, `approval/pushed`, and `approval/resolved` carry the same
state to connected clients; the `approval/resolved` params carry the `source`
that answered it (`phone`, `web`, `timeout`, or the source passed on the
request).

```toml
[approval_push]
enabled = true
provider = "ntfy"
url = "https://ntfy.sh/my-tippletree-topic"
public_url = "http://192.168.1.20:8787"
timeout_secs = 300
```

Bind `tipple serve --web --host 0.0.0.0` (trusted LAN only) or use a tunnel so
the phone can reach `public_url`. With `timeout_secs` set, unanswered
approvals expire as a deny. The approval page uses the same access token as
`/ui`, so the link is a bearer credential; anyone with the link can answer
that one approval and reach the rest of the API, so keep the notification
channel private.

## Exposure rules and security

The default bind is `127.0.0.1`, and the token is required for every API and
SSE call. The web server has the same capabilities as the local Tipple
session, including running shell tools with approval.

- **Localhost only (default):** use a browser on the same machine. Corporate
  proxies and browser extensions can still reach localhost, so keep the token
  private and close the process when finished.
- **`--host 0.0.0.0` / LAN:** this exposes the server to every host that can
  reach your machine, including other devices on the same network. Anyone
  with the token can run tools and read workspace files. Use it only on a
  trusted network, prefer a firewall or SSH tunnel, use `--token` with a
  strong random value if you need a stable URL, and stop the server when you
  are done. Prefer an SSH tunnel (`ssh -L 8787:127.0.0.1:8787 host`) over
  binding a public interface.
- **Never expose to the public internet** without an authenticating reverse
  proxy and TLS. The token is a bearer credential and the server is not a
  multi-user isolation boundary.
- Do not share the printed URL in chat or logs; it contains the token. Change
  it with `--token` or restart with a fresh generated token.
