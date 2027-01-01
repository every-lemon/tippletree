# Test-impact mapping

`test_impact` answers "which tests do I need to run after these changes?" It
maps a list of changed files to the tests most likely affected, using test
naming conventions and the repository's file dependency graph (the same graph
the [repository map](repo-map.md) builds).

## How a changed file maps to tests

For each changed file the mapper collects tests from three sources:

| Source | Reason text | Example |
| --- | --- | --- |
| The changed file is itself a test | `changed test file` | `src/lib.rs` changes and contains `#[cfg(test)]` |
| Naming convention | `named test for <file>` | `src/util.rs` → `tests/util.rs`, `src/util_test.rs`; `web/app.ts` → `web/app.test.ts`, `web/__tests__/app.test.ts`; `pkg/calc.py` → `tests/test_calc.py`; `svc/order.go` → `svc/order_test.go` |
| Dependency graph | `depends on <file>` | any test that imports the changed file directly or transitively (up to 8 hops) |

Naming conventions by language:

| Language | Candidates for `dir/stem.ext` |
| --- | --- |
| Rust | `dir/stem_test.rs`, `dir/stem_tests.rs`, `dir/stem/tests.rs`, `<crate>/tests/stem.rs`, `<crate>/tests/stem_test.rs` |
| TypeScript / JavaScript | `dir/stem.test.{ts,tsx,js,jsx}`, `dir/stem.spec.{ts,tsx,js,jsx}`, `dir/__tests__/stem{.test,.spec}.{ts,tsx,js}` |
| Python | `dir/test_stem.py`, `dir/stem_test.py`, `dir/tests/...`, or any `test_stem.py` / `stem_test.py` in the workspace |
| Go | `dir/stem_test.go` |

A file counts as a test when its path is under `tests/`, `test/`,
`__tests__/`, `spec/`, `specs/`, or `e2e/`, when its name is `test_*`,
`*_test.*`, `*_spec.*`, or contains `.test.` / `.spec.`, or when its
contents contain test framework markers (`#[cfg(test)]` / `#[test]` in Rust,
`def test_` / `class Test` in Python, `func Test` / `func Benchmark` in Go,
`describe(` / `it(` / `test(` / `expect(` in TypeScript and JavaScript).

Changed files with no mapped tests are listed as `(no tests mapped)` so you
know what is uncovered.

## `test_impact` tool

The built-in `test_impact` tool (default permission `allow`) returns the
impact report as text.

| Argument | Meaning |
| --- | --- |
| `files` | array of workspace-relative paths to map; omit to use working-tree changes from git |
| `format` | `text` (default) or `json` |

Example text output:

```text
test impact · 1 changed files · 2 tests
  src/util.rs
    src/helper_test.rs  [depends on src/util.rs]
    tests/util_test.rs  [named test for src/util.rs]
```

The JSON form is `{ changed: [{ path, tests: [{ path, reasons }] }], tests, mapped_files }`.

## `tipple impact` CLI

```sh
tipple impact src/util.rs
tipple impact src/util.rs part/tools/src/ast.rs --json
tipple impact
```

Without file arguments the CLI maps the current git working-tree changes.
Passing a path or directory reports the tests that depend on it; paths can be
workspace-relative, `./`-prefixed, or absolute inside the workspace.

## Limits

- Dependency edges come from the repository map, so files in skipped
  directories (`.git`, `node_modules`, `target`, `.venv`, `vendor`,
  `third_party`, `dist`, `build`) or larger than 256 KiB are not in the graph.
- Transitive dependents are followed up to 8 hops.
- Test discovery is heuristic: tests that exercise a file without importing
  it by name (for example through dynamic loading or a test harness registry)
  need to be added manually.
