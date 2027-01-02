# Repository health dashboard

`tipple health` (and the `repo_health` tool) summarises the health of one or
more repositories so the agent and the person can spot what needs attention.

| Section | What it reports |
| --- | --- |
| Tests | Test files and cases per language (Rust `#[test]`/`#[tokio::test]`, JS/TS `it(`/`test(`, Python `def test_`, Go `func Test`) |
| Coverage | Detected coverage runner plus any existing report (`coverage/coverage-summary.json`, `coverage.json`, `coverage.out`, `lcov.info`) with overall percentage |
| Dependencies | Declared dependency count per manifest (`Cargo.toml`, `package.json`, `pyproject.toml`, `requirements.txt`, `go.mod`), newest lockfile and its age in days, and whether the lockfile is older than 90 days |
| Issues | Open issue count and up to five recent titles from `gh issue list`; reported unavailable when `gh` is missing or unauthenticated, or skipped with `--no-issues` |
| Hotspots | Files with the highest churn × size score from `git log` over the window (default 90 days) |

## Commands

```sh
tipple health
tipple health --json
tipple health repo-a repo-b --html > health.html
tipple health --days 30 --limit 5 --no-issues
```

`--html` renders a self-contained dashboard with one card per repository, so
several repositories can be compared side by side. `--json` emits the report
object for one repository or an array for several.

## Multi-workspace dashboard

`tipple dashboard [path...]` puts several repositories and their sessions side
by side. Each workspace card combines the health report with activity from the
session store and usage ledger: session count, messages, spend, tokens, last
active time, hotspots, and the most recent sessions in that workspace.

| Flag | Meaning |
| --- | --- |
| `--days <n>` | window for hotspots, dependency age, and activity totals (default 90) |
| `--limit <n>` | maximum hotspots per workspace (default 5) |
| `--session-limit <n>` | maximum sessions overall and per workspace (default 10) |
| `--no-issues` | skip the `gh issue list` query |
| `--json` | emit `window_days`, `workspaces`, and `sessions` |
| `--html` | render a self-contained dashboard with workspace cards and a sessions table |

```sh
tipple dashboard
tipple dashboard ~/src/app ~/src/api
tipple dashboard ~/src/app ~/src/api --html > workspaces.html
```

## Local web dashboard server

`tipple dashboard serve [--port 8788] [--token <token>] [--days 30]
[--session-limit 10] [--no-issues]` starts a local-only, read-only web
dashboard bound to `127.0.0.1`:

- Per-run access token (generated unless `--token` is given). Open the URL it
  prints (`http://127.0.0.1:<port>/?token=<token>`); the page sets an
  HttpOnly `SameSite=Strict` cookie for its API calls, and API clients may use
  `Authorization: Bearer <token>`, `X-Dashboard-Token`, or the cookie.
- Host and Origin headers are checked against loopback addresses so other
  local processes and DNS-rebinding pages cannot read it silently; only `GET`
  requests are served.
- Self-contained HTML/CSS/JS embedded in the binary (no external assets),
  auto-refreshing every 30 seconds.
- Routes: `GET /` (page), `GET /api/dashboard`, `GET /api/stats`,
  `GET /api/health`, `GET /api/sessions`, `GET /api/tasks`, `GET /api/activity`,
  `GET /api/swarm/queue`, `GET /healthz`, and the WebSocket upgrade
  `GET /ws/tasks` that streams the `/api/tasks` snapshot whenever it changes
  (the page uses it instead of polling tasks).
- `--print-url` prints the tokenised URL and exits without serving.

```sh
tipple dashboard serve
tipple dashboard serve --port 9001 --days 14
```

## Tool

The `repo_health` tool takes `days`, `limit`, and `skip_issues` and returns the
same report as JSON, so the agent can inspect test coverage, dependency
freshness, open issues, and hotspots before planning changes.
