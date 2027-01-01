# Language servers

TippleTree ships a generic Language Server Protocol client that speaks to
language servers for TypeScript/JavaScript, Python, Go, and Rust. It handles
the `initialize` handshake, `textDocument/didOpen` and
`textDocument/didChange`, collects `textDocument/publishDiagnostics`, and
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
```

- `action`: `diagnostics`, `hover`, `definition`, or `symbols`.
- `path`: workspace-relative file path for single-file actions.
- `files`: workspace-relative file paths for batch `diagnostics`; files are
  grouped per language and checked on one server per language.
- `line`: 1-based line number for `hover` and `definition`.
- `character`: 0-based character column.

`diagnostics` returns the detected server, counts, and one entry per
diagnostic with `file`, `language`, `server`, `level`, `message`, `code`,
`source`, and 1-based `line` plus `character`. `hover`, `definition`, and
`symbols` return the server's raw LSP result.

The existing `rust_lsp` tool shares the same client and remains available
for rust-analyzer diagnostics, hover, definition, and document symbols.

## Limits

Each tool call starts a fresh server process and shuts it down afterwards, so
no background processes linger between calls. Diagnostics wait up to 15
seconds for `publishDiagnostics`; requests time out after 30 seconds. Large
projects may need a warmed server before first diagnostics arrive.
