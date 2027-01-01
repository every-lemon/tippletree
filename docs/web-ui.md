# TippleTree Web UI

`tipple serve --web` starts the same TippleTree app-server used by the TUI and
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
TippleTree Web UI: http://127.0.0.1:8787/ui?token=4f2c…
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
| `--cwd` | current directory | Workspace root used by new sessions |

`tipple serve` without `--web` keeps the existing stdin/stdout JSON-RPC
transport for editors and IDEs.

## Screens and behaviour

- **Sessions** — list saved sessions, resume one, or start a new session.
- **Transcript** — streams `message/delta`, `reasoning/delta`, tool rows,
  usage updates, and turn completion/completion errors over SSE. Tool output
  is collapsible and rendered with `textContent`, never `innerHTML`.
- **Composer** — Enter sends, Shift+Enter inserts a newline, and image
  attachments are sent as base64 data to the existing `session/prompt`
  method.
- **Approvals** — `permission/request` opens a modal with Approve once,
  Always allow, and Deny; the response is relayed to the same app-server
  approval gate used by the TUI.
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
and `Esc` closes overlays. The layout works from 420 px wide upward and uses
the TippleTree palette: Ink (`#0D1F1A`), Snow (`#EAF4EE`), Canopy Green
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
| `POST /api/rpc` | required | Send one JSON-RPC request/response through the app-server |
| `GET /api/events` | required | SSE stream of app-server notifications and server-to-client requests |
| `POST /api/permission` | required | Answer a `permission/request` with `allow_once`, `always`, or `deny` |
| `POST /api/review` | required | Answer a `review/request` with hunk choices |
| `POST /api/second_opinion` | required | Answer a `second_opinion/request` with `resolved` or an override reason |
| `POST /api/prompt` | required | Convenience prompt submission through `session/prompt` |
| `GET /api/status` | required | Server version, default model/provider, and active jobs |

Tokens are accepted from `Authorization: Bearer <token>`,
`X-Tipple-Token`, the `token` query parameter (used by `EventSource`), or the
`tipple_token` cookie. API calls without a valid token receive `401`. Model
output, tool output, paths, and diffs are written with DOM text nodes; the
client never injects model output through `innerHTML`.

## Exposure rules and security

The default bind is `127.0.0.1`, and the token is required for every API and
SSE call. The web server has the same capabilities as the local TippleTree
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
