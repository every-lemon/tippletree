# Hotspot analysis

`hotspots` finds the files most worth attention by ranking them on two
signals multiplied together: how often they change (churn from git history)
and how complex they are (cyclomatic complexity from the syntax tree).

## How a hotspot is scored

For every supported source file touched in the history window:

| Field | Meaning |
| --- | --- |
| `commits` | commits in the window that changed the file |
| `lines` | current line count |
| `complexity` | cyclomatic complexity (1 + branch nodes) |
| `score` | `commits × complexity` |

Files are sorted by score descending, then commits, then path. A file that is
complex but never changes is not a hotspot, and a file that changes often but
is trivial is cheap to change; high on both is the risky intersection.

Branch nodes counted per language:

| Language | Nodes |
| --- | --- |
| Rust | `if_expression`, `match_arm`, `while_expression`, `loop_expression`, `for_expression` |
| TypeScript / JavaScript | `if_statement`, `for_statement`, `for_in_statement`, `while_statement`, `do_statement`, `switch_case`, `catch_clause`, `ternary_expression` |
| Python | `if_statement`, `elif_clause`, `for_statement`, `while_statement`, `except_clause`, `conditional_expression`, `boolean_operator` |
| Go | `if_statement`, `for_statement`, `expression_switch_statement`, `type_switch_statement`, `select_statement`, `expression_case`, `type_case`, `communication_case` |

Churn is read with `git log --since="<days> days ago" --name-only
--pretty=format: --relative`, so it reflects committed history in the current
repository (uncommitted edits do not count). Files larger than 256 KiB and
non-source files are skipped.

## `hotspots` tool

The built-in `hotspots` tool (default permission `allow`) returns the ranked
report.

| Argument | Meaning |
| --- | --- |
| `days` | history window in days (default 90) |
| `limit` | maximum hotspots returned (default 20) |
| `path` | optional workspace-relative subdirectory to analyse |
| `format` | `text` (default) or `json` |

Example text output:

```text
hotspots · last 90 days · 42 changed source files · top 3
  1. part/loop/src/agent.rs [rust] score 1260 · 35 commits · 4303 lines · complexity 36
  2. part/tui/src/state.rs [rust] score 540 · 20 commits · 8798 lines · complexity 27
  3. part/cli/src/lib.rs [rust] score 320 · 16 commits · 4858 lines · complexity 20
```

`format = "json"` returns `{ days, files, hotspots: [{ path, language, commits, lines, complexity, score }] }`.

## `tipple hotspots` CLI

```sh
tipple hotspots
tipple hotspots --days 30 --limit 10
tipple hotspots part/tools --json
```

The CLI reads the repository at the current directory (or `--cwd`). If the
directory is not a git repository the command fails with the git error.

## Using it in the loop

Pair the ranking with the [test-impact mapping](test-impact.md): run
`tipple impact <hotspot file>` for a hotspot you are about to change to see
which tests to run, and use the [repository map](repo-map.md) to see who
depends on it.
