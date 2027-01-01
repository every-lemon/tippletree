# Repository map

TippleTree builds a repository map of the workspace: every supported source
file, the symbols it defines, and the workspace files it depends on. Files are
ranked by dependency centrality so the most connected code surfaces first. The
map is available to the agent as the `repo_map` tool, to scripts as `tipple
map`, and to the person in the TUI **Map** side panel tab.

## What the map contains

For each source file the map records:

| Field | Meaning |
| --- | --- |
| `path` | workspace-relative path with `/` separators |
| `language` | `rust`, `typescript`, `python`, or `go` |
| `symbols` | defined symbols with `name`, `kind`, and 1-based `line` |
| `deps` | workspace files this file imports or references |
| `dependents` | workspace files that depend on this file |
| `rank` | PageRank centrality over the file dependency graph |

Supported languages and symbols:

| Language | Extensions | Symbols | Dependency sources |
| --- | --- | --- | --- |
| Rust | `.rs` | `fn`, `struct`, `enum`, `trait`, `impl`, `const`, `static`, `type`, `mod`, `macro`, `union` | `use` paths (`crate::`, `self::`, `super::`, workspace crate names) and `mod` declarations |
| TypeScript / JavaScript | `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.jsx`, `.mjs`, `.cjs` | `function`, `method`, `class`, `interface`, `type`, `enum` | relative `import`/`export ... from` and `require(...)` specifiers |
| Python | `.py`, `.pyi` | `def`, `class` | `from x import y` (including relative `.` / `..` imports) and `import x.y` |
| Go | `.go` | `func`, `method`, `type` | `import` paths matched against workspace package directories |

`deps` are resolved to real workspace files, so a Rust `use crate::util::run`
links to `src/util.rs`, a TypeScript `./lib/helper` links to
`web/lib/helper.ts`, and a Go import ending in `pkg/util` links to every file
in that package directory. Edges to external packages (`std`, `fmt`, npm
packages) are dropped.

## Ranking

Ranks are a damped PageRank over the file graph (25 iterations, damping 0.85)
where an edge points from a file to each file it depends on. A file that many
files (and many important files) depend on ranks highest, so shared library
modules come first and leaf scripts come last. Files are sorted by rank and
then path.

## `repo_map` tool

The built-in `repo_map` tool (default permission `allow`) builds the map for
the current workspace and returns it as text.

| Argument | Meaning |
| --- | --- |
| `path` | optional workspace-relative directory to map instead of the whole workspace |
| `limit` | maximum files to show (default 30) |
| `symbols` | maximum symbols listed per file (default 8) |
| `format` | `text` (default) or `json` |

Example text output:

```text
repo map · 132 files · 1843 symbols · 210 links
  1. part/tools/src/ast.rs [rust] rank 0.0123 · 14 symbols · 2 deps · 4 dependents
     fn query_matches:92  fn structural_search:201  struct AstMatch:70
     deps: part/tools/src/lib.rs, part/tools/src/builtins/ast.rs
  2. part/tools/src/registry.rs [rust] rank 0.0098 · 9 symbols · 1 deps · 6 dependents
     ...
```

`format = "json"` returns the same data as `{ root, files: [...], edges }`.

## `tipple map` CLI

```sh
tipple map
tipple map --limit 15 --symbols 4
tipple map part/tools --json
```

The positional argument is an optional subdirectory to map; `--json` emits the
structured map. Directories skipped while mapping: `.git`, `node_modules`,
`target`, `.tipple`, `.venv`, `dist`, `build`, `vendor`, `third_party`,
`__pycache__`, `.next`, and `.cache`; files larger than 256 KiB are ignored,
and the map caps at 2000 files with up to 200 symbols per file. On a large
monorepo with vendored trees, map a subdirectory (for example `tipple map
part`) to keep the map focused.

## TUI Map panel

Press `8` (or choose **Panel: Map** in the command palette, or click the Map
tab) to open the Map side-panel tab. It shows the `files · symbols · links`
summary followed by the top-ranked files, each with its language, rank,
dependency and dependent counts, its symbols (`fn run:12`), and its resolved
dependencies. The panel rebuilds when the tab is selected and after a turn
completes while the tab is open, and it scrolls with the usual side-panel keys
(`j`/`k`, `PgUp`/`PgDn`). The tab is bound to the `map_tab` action (`8` by
default), so it can be remapped through `tipple keys set map_tab <chord>`.

## Configuration

The map needs no configuration. Linting rules and related quality tools are
described in [quality.md](quality.md); structural queries over the same
languages are described in [ast.md](ast.md).
