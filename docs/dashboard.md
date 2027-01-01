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

`--days` sets the window for hotspots, dependency age, and activity (default
90 for the printed dashboard, 30 for `serve`), `--limit` caps hotspots per
workspace (default 5), `--session-limit` caps the sessions listed (default 10),
and `--no-issues` skips the open issue query. `dashboard serve --print-url`
prints the URL and exits without serving. See [health.md](health.md) for the
per-repository health report and [commands.md](commands.md#tipple-dashboard)
for every flag.
