# Self-hosted dashboard walkthrough

`tipple dashboard serve` runs the workspace dashboard on `127.0.0.1` behind an
access token, so a browser on the same machine (or an SSH tunnel) can watch
several repositories' health, session activity, hotspots, and tasks.

## 1. Start the server

```sh
export DASHBOARD_TOKEN="$(openssl rand -hex 16)"
tipple dashboard serve --port 8788 --token "$DASHBOARD_TOKEN"
```

The server prints its URL and stays loopback-only:

```text
TippleTree dashboard: http://127.0.0.1:8788/?token=...
Local only (127.0.0.1). Press Ctrl+C to stop.
```

`--print-url` prints that URL and exits without serving, which is handy for
scripts. Useful flags: `--days <n>` (analytics and activity window, default 30
for `serve`), `--session-limit <n>`, and `--no-issues` to skip the open-issue
query in the repo health card.

## 2. Sign in and get the session cookie

Open the printed URL in a browser: the first token-carrying visit sets an
HttpOnly, `SameSite=Strict` `tipple_dashboard` cookie, and the page keeps using
it for `/api/*` calls. The same handshake from the shell:

```sh
curl -sS -D - -o /dev/null "http://127.0.0.1:8788/?token=$DASHBOARD_TOKEN" | grep -i set-cookie
# Set-Cookie: tipple_dashboard=...; Path=/; HttpOnly; SameSite=Strict
```

Authenticated calls accept any of four token forms:

```sh
# session cookie set above
curl -sS -H "Cookie: tipple_dashboard=$DASHBOARD_TOKEN" http://127.0.0.1:8788/api/whoami
# Authorization: Bearer
curl -sS -H "Authorization: Bearer $DASHBOARD_TOKEN" http://127.0.0.1:8788/api/dashboard
# x-dashboard-token header
curl -sS -H "x-dashboard-token: $DASHBOARD_TOKEN" http://127.0.0.1:8788/api/tasks
# token query parameter
curl -sS "http://127.0.0.1:8788/api/stats?token=$DASHBOARD_TOKEN"
```

A request with no token, or a wrong one, gets `401` with a hint to open the
printed URL.

## 3. Health and data endpoints

```sh
curl -sS http://127.0.0.1:8788/healthz
# {"ok":true,"service":"tipple-dashboard"}
```

`/healthz` is the one unauthenticated endpoint, for liveness probes. Everything
else needs the token:

| Route | Returns |
| --- | --- |
| `GET /` | the dashboard page |
| `GET /api/dashboard` | combined dashboard JSON for the served workspace |
| `GET /api/health` | the repository health report (`?days=<n>`) |
| `GET /api/stats` | cost and token analytics |
| `GET /api/sessions` | recent saved sessions |
| `GET /api/tasks` | live sessions and tasks |
| `GET /api/activity` | session activity |
| `GET /api/whoami` | resolved user, role, and `can_act` flag |
| `POST /api/actions/report` | write `dashboard-report.html` (editor or owner) |

## 4. Roles and actions

When the configured workspace has a `members.toml`, each authenticated request
resolves the caller's role. Viewers can `GET` but get `403` on actions; editors
and owners can act. Try the report action:

```sh
curl -sS -X POST -H "Authorization: Bearer $DASHBOARD_TOKEN" \
  http://127.0.0.1:8788/api/actions/report
# {"path":"/repo/dashboard-report.html","bytes":3691}
```

Other non-GET requests return `405`. A workspace without `members.toml` keeps
the single-user owner behaviour.

## Notes

- The server is loopback-only; for a remote machine use an SSH tunnel
  (`ssh -L 8788:127.0.0.1:8788 host`) instead of exposing the port.
- The token is a bearer credential: keep it out of shared logs and rotate it by
  restarting with a fresh `--token` (or omitting it to generate one per run).

See [docs/dashboard.md](../docs/dashboard.md) for the dashboard data model and
team roles.
