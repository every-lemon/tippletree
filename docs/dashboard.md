# Workspace dashboard

`tipple dashboard` shows several workspaces side by side: each repository's
health report combined with session activity (session count, messages, spend,
tokens, last active time), hotspots, and recent sessions from the session store
and usage ledger.

```sh
tipple dashboard
tipple dashboard repo-a repo-b --html > workspaces.html
tipple dashboard serve --port 8788 --token <token>
```

| Command | Meaning |
| --- | --- |
| `tipple dashboard [paths...] [--days <n>] [--limit <n>] [--session-limit <n>] [--no-issues] [--json]` | print the combined dashboard for the given workspaces |
| `tipple dashboard --html` | render a self-contained HTML dashboard |
| `tipple dashboard serve [--port <p>] [--token <t>] [--days <n>] [--session-limit <n>] [--no-issues] [--print-url]` | serve a token-authenticated dashboard on `127.0.0.1` (port 8788 by default; token generated per run when omitted) |

The recent-session list covers only sessions whose working directory is inside
one of the reported workspaces (a workspace path includes its subdirectories),
so a single-repository report never shows sessions from other repositories on
the machine.

`--days` sets the window for hotspots, dependency age, and activity (default
90 for the printed dashboard, 30 for `serve`), `--limit` caps hotspots per
workspace (default 5), `--session-limit` caps the sessions listed (default 10),
and `--no-issues` skips the open issue query. `dashboard serve --print-url`
prints the URL and exits without serving. See [health.md](health.md) for the
per-repository health report and [commands.md](commands.md#tipple-dashboard)
for every flag.

## Cost and usage chart

The served dashboard's **Cost analytics** panel charts spend and token usage per
day from the usage ledger. A **Window** selector switches the chart between the
last 7, 14, and 30 days; changing it re-reads `/api/stats?days=<n>` for that
window, so the bars, the per-day token counts, and the window summary
(days shown, total spend, tokens, requests) all follow the selection. Hovering
a bar shows that day's spend, tokens, and request count. The default window is
14 days.

## Team workspaces and roles

The server is loopback-only and every request needs the access token (query
parameter, `Authorization: Bearer`, `x-dashboard-token` header, or the
`tipple_dashboard` cookie set after the first token-carrying visit). On top
of that, when the configured workspace has a `members.toml` (see
[teams.md](teams.md)), each authenticated request resolves the caller's role:

| Role | Reads (GET) | Actions (POST) |
| --- | --- | --- |
| viewer | allowed | 403, `requires editor` |
| editor | allowed | allowed |
| owner | allowed | allowed |

The caller is `TIPPLE_WORKSPACE_USER`, `[workspace] user`, or the login
name, the same resolution the workspace commands use. A name that is not in
`members.toml` is refused with 403. A workspace without `members.toml` (or
without `[workspace] path`) keeps the owner-level local behaviour, so the
single-user dashboard is unchanged.

`GET /api/whoami` returns the resolved user, role, and `can_act` flag, and
the page appends the role to its header and hides the Export button for
viewers.

### Live task stream

The page opens a WebSocket to `GET /ws/tasks` with the dashboard cookie. The
upgrade goes through the same Host, Origin, token, and workspace-role checks
as the JSON routes, answers `101 Switching Protocols`, and then pushes the
`/api/tasks` snapshot (pending todos and live sessions, `?days=<n>` window
included) whenever it changes, checked once a second. While the socket is
open the page stops polling `/api/tasks`; if it closes, the page reconnects
every 5 seconds and falls back to the 30-second poll meanwhile.

### Actions

`POST /api/actions/report` (editor or owner) renders the current dashboard as
the self-contained HTML page and writes it to `dashboard-report.html` in the
configured workspace folder (or the served working directory when no
workspace is configured). It answers `{"path": ..., "bytes": ...}` and writes
nothing for viewers, who get the 403 above. Other non-GET requests return
405 once the role gate passes.
