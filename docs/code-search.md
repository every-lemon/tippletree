# Semantic code search

`code_search` is a local, deterministic symbol index over the workspace built
with tree-sitter and ranked search across symbols, file paths, and content
lines. It needs no network and no embeddings service. The same index backs the
`tipple code-search <query>` CLI command.

## Index

The index walks the workspace, skipping VCS and build directories, and stores
per-file records: path, size, modification time, extracted symbols, and
content lines:

- **Rust**: functions, structs, enums, traits, impls, constants, types,
  modules, and macros.
- **TypeScript/JavaScript**: functions, classes, methods, interfaces, type
  aliases, enums, and variable declarations.
- **Python**: functions and classes.
- **Go**: functions, methods, and type specs.

Each symbol records its name, kind, 1-based line, and enclosing container, so
methods appear as `Type::method`. Files over 512 KiB and non-text extensions
are skipped, and the index is capped at 5000 files.

## Incremental rebuild

The index is cached under `<state dir>/code_index/<hash-of-root>.json`. Each
run compares size and modification time per file: unchanged files are reused
from the cache, changed or new files are re-parsed, and files that disappeared
are dropped. The response reports the counters (`files_indexed`,
`files_skipped`, `files_removed`, `symbols`). `rebuild: true` ignores the
cache and starts from scratch.

## Ranking

Results are sorted by score, then path, line, and kind:

| Match | Score |
| --- | --- |
| Symbol name equals query | 110 |
| Symbol name starts with query | 90 |
| Symbol name contains query | 80 |
| Symbol name contains every term | 65 |
| Path ends with query (or contains every term) | 60 / 45 |
| Content line contains every term | 25 |

Queries are matched case-insensitively; multi-word queries require every term.
Duplicates with the same path, line, and kind are dropped and results are
limited by `limit` (default 20, maximum 100).

## Agent tool

```json
{"query": "parse_config", "limit": 10}
{"query": "engine", "rebuild": true}
```

The `code_search` tool returns JSON:

```json
{
  "query": "parse_config",
  "hits": [
    {
      "path": "src/config.rs",
      "line": 42,
      "kind": "symbol/function",
      "name": "parse_config",
      "score": 110,
      "snippet": "pub fn parse_config(path: &Path) -> Result<Config> {"
    }
  ],
  "stats": {"files_indexed": 12, "files_skipped": 340, "files_removed": 0, "symbols": 980}
}
```

## CLI

```sh
tipple code-search parse_config
tipple code-search --limit 5 --json "engine"
tipple code-search --rebuild --cwd /repo "parse_config"
```

Text output prints one hit per line (`path:line  [kind] name  (score)`) and an
index summary; `--json` prints the same JSON payload as the tool.
