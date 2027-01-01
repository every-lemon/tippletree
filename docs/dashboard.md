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
| `tipple dashboard [paths...] [--days <n>] [--limit <n>] [--json]` | print the combined dashboard for the given workspaces |
| `tipple dashboard --html` | render a self-contained HTML dashboard |
| `tipple dashboard serve [--port <p>] [--token <t>] [--days <n>]` | serve a token-authenticated JSON dashboard over HTTP |

`--days` sets the window for hotspots, dependency age, and activity (default
90), and `--limit` caps hotspots per workspace (default 5). See
[health.md](health.md) for the per-repository health report and
[commands.md](commands.md#tipple-dashboard) for every flag.
