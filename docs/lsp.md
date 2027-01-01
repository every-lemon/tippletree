# Language servers

TippleTree ships a generic Language Server Protocol client that speaks to
language servers for TypeScript/JavaScript, Python, Go, and Rust. It handles
the `initialize` handshake, `textDocument/didOpen`, `textDocument/didChange`,
and `textDocument/didClose`, collects `textDocument/publishDiagnostics`, and
answers server-to-client requests such as `workspace/configuration`.

## Supported servers

The client detects the first server found on `PATH` for each language:

| Language | Extensions | Servers tried in order | Install |
| --- | --- | --- | --- |
| TypeScript / JavaScript | `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.jsx`, `.mjs`, `.cjs` | `typescript-language-server --stdio` | `npm install -g typescript-language-server typescript` |
| Python | `.py`, `.pyi` | `pyright-langserver --stdio`, `pyright --langserver`, `pylsp` | `pip install pyright` (or `python-lsp-server` for `pylsp`) |
| Go | `.go` | `gopls` | `go install golang.org/x/tools/gopls@latest` |
| Rust | `.rs` | `rust-analyzer` | `rustup component add rust-analyzer` |

If no server is installed, the tool reports every candidate it tried along
with the install command. Diagnostics still flow through the configurable
`diagnostics` tool (`[tools.diagnostics]`) and, for Rust, `cargo check`.

## Automatic diagnostics after edits

When a `write`, `edit`, or `apply_patch` call succeeds, the agent loop feeds
diagnostics for the edited files back into the same tool result:

- Rust files on a Cargo workspace append `[rust diagnostics]` from
  `cargo check`.
- TypeScript, Python, and Go files append `[lsp diagnostics]` when a server
  is available and at least one diagnostic is reported. Each language starts
  one server per turn and checks all edited files for that language.

The summary is capped at 4000 characters so large error lists do not crowd
out the model context.

## `lsp` tool

The `lsp` built-in tool (default permission `allow`) exposes the same client
to the agent interactively:

```json
{"action": "diagnostics", "path": "src/app.ts"}
{"action": "diagnostics", "files": ["src/app.ts", "src/util.ts"]}
{"action": "hover", "path": "main.py", "line": 12, "character": 4}
{"action": "definition", "path": "main.go", "line": 30, "character": 8}
{"action": "symbols", "path": "src/app.ts"}
{"action": "references", "path": "src/app.ts", "line": 4, "character": 6}
{"action": "rename", "path": "src/app.ts", "line": 4, "character": 6, "new_name": "total"}
{"action": "code_action", "path": "src/app.ts", "line": 4, "character": 6}
{"action": "code_action", "path": "src/app.ts", "line": 4, "character": 6, "title": "Organize imports"}
```

- `action`: `diagnostics`, `hover`, `definition`, `symbols`, `references`, `rename`, or `code_action`.
- `path`: workspace-relative file path for single-file actions.
- `files`: workspace-relative file paths for batch `diagnostics`; files are
  grouped per language and checked on one server per language.
- `line`: 1-based line number for `hover`, `definition`, `references`, and `rename`;
  `code_action` also accepts it (defaults to line 1, column 0).
- `character`: 0-based character column.
- `new_name`: replacement identifier for `rename`.
- `apply`: apply the workspace edits in place for `rename`/`code_action` (default `true`); `false` returns the raw edits.
- `title` / `index`: choose a code action from the listing by exact title, unique partial title, or list index; omit both to list them.

`diagnostics` returns the detected server, counts, and one entry per
diagnostic with `file`, `language`, `server`, `level`, `message`, `code`,
`source`, and 1-based `line` plus `character`. `hover`, `definition`, and
`symbols` return the server's raw LSP result.

`references` asks the server with `includeDeclaration: true` and returns
`server`, `language`, `count`, and a `locations` list with workspace-relative
`file`, 1-based `line`, and `character`. `rename` asks the
server for a `WorkspaceEdit`, rejects any edit path outside the workspace or
blocked by the sandbox write policy, applies every file's text edits in
descending position order, and reports `applied`, `total_edits`, and the edited
files with their edit counts.

`code_action` without `title` or `index` lists the actions at the cursor:
`language`, `server`, `count`, and `actions` with `index`, `title`, `kind`,
`preferred`, and `has_edit`. Selecting one resolves the action when the server
defers its edit to `codeAction/resolve`, then applies its `WorkspaceEdit` with
the same scope and sandbox write checks as `rename`. Actions that return a
command instead of an edit are reported unapplied with the command payload.

The existing `rust_lsp` tool shares the same client and remains available
for rust-analyzer diagnostics, hover, definition, and document symbols.

## Configuring servers

Language servers can be mapped to file extensions without relying on the
built-in detection list:

```toml
[[lsp.server]]
command = "ruby-lsp"
args = []
extensions = ["rb", "rake"]

[[lsp.server]]
command = "typescript-language-server"
args = ["--stdio"]
extensions = ["ts", "tsx", "js", "jsx"]
env = { NODE_ENV = "development" }

[lsp]
timeout_secs = 30
```

The first `[[lsp.server]]` whose `extensions` contains the file's extension
(run with its `command`, `args`, and `env`) is used. When none matches, the
built-in detection for TypeScript, Python, Go, and Rust still applies. Files
whose extension matches nothing get a message that names the extension and
points at `[[lsp.server]]` instead of failing silently. `timeout_secs`
overrides the 30 second request timeout.

## Client behavior

- **Handshake**: `initialize` advertises hover, definition, references,
  document symbols, rename (`prepareSupport`), code actions (quickfix and
  organize-imports literal kinds), diagnostics, and workspace folders; server
  requests such as `workspace/configuration` are answered.
- **Cancellation**: a request that exceeds its timeout sends
  `$/cancelRequest` for that id and reports a timeout; the session stays
  usable for later requests.
- **Shutdown**: the client sends the `shutdown` request (bounded wait), then
  the `exit` notification, waits briefly for the process to leave, and kills
  it if it does not.

## Limits

Each tool call starts a fresh server process and shuts it down afterwards, so
no background processes linger between calls. Diagnostics wait up to 15
seconds for `publishDiagnostics`; requests time out after 30 seconds unless
`[lsp] timeout_secs` overrides it. `[lsp] diagnostics_timeout_secs` is
accepted in config but currently reserved: diagnostics always use the 15
second wait. Large projects may need a warmed server before first diagnostics
arrive.
