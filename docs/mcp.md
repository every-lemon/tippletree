# MCP servers

TippleTree can connect to Model Context Protocol (MCP) servers over stdio or
streamable HTTP and expose their tools to the agent.

## Configuration

Servers live in the top-level `[mcp]` table of `config.toml`, keyed by server
name. The older nested `[mcp.servers.<name>]` layout is still accepted.

```toml
[mcp.docs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]
env = { TOKEN = "..." }
enabled = true
timeout_ms = 15000

[mcp.remote]
url = "https://mcp.example.test/mcp"
headers = { Authorization = "Bearer ..." }
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `command` | string | `""` | executable used to start a stdio server |
| `args` | array of strings | `[]` | arguments for the command |
| `env` | table of strings | `{}` | extra environment for the server process; the host environment is scrubbed down to the allowed variables (no `*_TOKEN`, `*_API_KEY`, or secret-named variables) unless a key is set here |
| `url` | string | `""` | endpoint for a streamable HTTP server |
| `headers` | table of strings | `{}` | extra HTTP request headers |
| `bearer_token` | string | unset | optional `Authorization: Bearer` token for HTTP |
| `transport` | string | inferred | `stdio`, `http`, or `streamable-http`; a `url` without a command implies HTTP |
| `timeout_ms` | integer | client default | per-server request timeout |
| `enabled` | bool | `true` | set to `false` to keep the entry but skip it |

## CLI

`tipple mcp` manages configured servers without touching the TUI and works
when stdin/stdout are not a TTY.

```sh
tipple mcp list
tipple mcp add docs -- npx -y @modelcontextprotocol/server-filesystem /tmp
tipple mcp add remote --url https://mcp.example.test/mcp --header Authorization=Bearer\ token
tipple mcp test docs
tipple mcp remove docs
```

### Catalog

`tipple mcp catalog [query]` lists well-known MCP servers with their
transport, launch command or URL, the variables they need, and their tags.
Pass a query to search names, descriptions, and tags, and `--json` for a
machine-readable list.

```sh
tipple mcp catalog
tipple mcp catalog browser
tipple mcp catalog --json
```

`tipple mcp install <name>` adds a catalog entry to `[mcp]` under its own
name, or under `--alias <name>` when you want more than one instance. Values
for the variables an entry declares (tokens, keys, team ids) are passed with
`--env KEY=VALUE`; the command fails and names every missing variable before
writing anything. Variables used inside arguments, URLs, or headers are
substituted from the same values, and stdio servers also receive them in the
server's `env` table.

```sh
tipple mcp install filesystem
tipple mcp install playwright --alias browser
tipple mcp install github --env GITHUB_TOKEN=<value>
tipple mcp install slack --env SLACK_BOT_TOKEN=<value> --env SLACK_TEAM_ID=<value>
tipple mcp test github
```

Catalog entries ship with TippleTree and cover the reference servers
(filesystem, git, memory, sequential-thinking, time, fetch, everything) plus
browser automation, search, GitHub's hosted endpoint, Sentry, and Slack. Any
other server can still be added by hand with `tipple mcp add`.

- `list` prints each server with enabled/disabled state, transport, command or
  URL, and any configured timeout.
- `add` writes `[mcp.<name>]` to config; use `--env KEY=VALUE` and
  `--header KEY=VALUE` (repeatable), `--url` for HTTP, or `-- <command> [args...]`
  for stdio.
- `test` connects, performs the initialize handshake, lists tools, reports the
  count and namespaced tool names, then shuts the server down cleanly.
- `remove` deletes the server entry.

## Runtime behaviour

On agent turns, enabled servers are started and initialized with JSON-RPC 2.0
over newline-delimited stdio (or POST/SSE for streamable HTTP). `tools/list`
definitions are registered under `mcp__<server>__<tool>` with their JSON
schemas passed through unchanged, and calls route back to the owning server.

MCP tools go through the same permission and sandbox policy as built-in tools:
their namespaced names can be configured in `[tools] permissions` or
`[tools.rules]` (default `ask`), and denied calls are never forwarded. Each
server has its own timeout, malformed or dead servers surface a readable error
without crashing the turn, and live connections shut down cleanly when the
turn ends.
