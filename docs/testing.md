# Test runner integration

Tipple ships a `test_run` tool that detects the workspace's test runner,
runs it, and returns a structured report so the agent can see exactly which
tests failed and where without scraping raw terminal output.

## Detection

The tool (default permission `allow`) picks a runner from the workspace root
(or from the `path` subdirectory):

| Project marker | Runner | Command |
| --- | --- | --- |
| `Cargo.toml` | cargo | `cargo test --no-fail-fast` |
| `go.mod` | go | `go test ./...` |
| `package.json` with `vitest` or `vitest.config.*` | vitest | `npx vitest run --reporter=json` |
| `package.json` with `jest` or `jest.config.*` | jest | `npx jest --json` |
| other `package.json` | npm | `npm test` |
| `pyproject.toml`, `pytest.ini`, `setup.py`, `setup.cfg`, `tox.ini`, `requirements.txt`, or a `tests/` directory | pytest | `pytest -q` |

An explicit `command` argument (for example `make check`) overrides detection.

## Arguments

| Argument | Meaning |
| --- | --- |
| `filter` | Test name filter passed to the runner (`cargo test <filter>`, `go test -run <filter>`, `vitest -t`, `jest -t`, `pytest -k <filter>`) |
| `command` | Shell-split command override |
| `path` | Subdirectory inside the workspace to run in |
| `timeout_ms` | Run timeout, default 300000 ms (five minutes) |

A `path` outside the workspace is rejected with `path must stay inside the
workspace`, and an empty workspace returns `no test runner detected` listing
the markers that were looked for.

## Structured result

The tool returns JSON:

```json
{
  "runner": "cargo test",
  "command": "cargo test --no-fail-fast",
  "ok": false,
  "passed": 15,
  "failed": 1,
  "ignored": 0,
  "failures": [
    {
      "name": "packages::tests::rolls_back_manifest",
      "file": "part/tools/src/packages.rs",
      "line": 42,
      "message": "assertion `left == right` failed"
    }
  ],
  "output_tail": "..."
}
```

- Cargo output is parsed from libtest lines: `test <name> ... ok|FAILED|ignored`,
  per-binary `test result:` summaries, and the `---- <name> stdout ----` failure
  blocks; the panic location supplies `file` and `line`.
- Vitest and jest are parsed from their JSON reporters: `testResults` drive the
  per-test status and failure messages, with the first location in a failure
  message supplying `file` and `line`.
- pytest is parsed from `FAILED <nodeid> - <message>` lines and the final
  summary counts.
- `go test` is parsed from `--- FAIL: <name>` blocks and the `file.go:line:`
  message lines.
- Any other command falls back to the same heuristics in order.

Up to 50 failures are returned, each message clipped to 600 characters, plus a
40,000-character tail of the raw output for context. The tool result is marked
as an error when the runner exits non-zero or any failure was parsed, so a
failing run stops a sequential tool loop the same way a failing `lint` call
does.

Example:

```json
{"filter": "packages::tests"}
```

runs only the matching tests and returns the same report shape.

## Running only the tests that cover changed files

`tipple test affected` maps the changed files to the test targets that cover
them instead of running the whole suite: Rust sources resolve to their cargo
package plus a matching integration test target, JS/TS and Python modules
resolve to test files sharing the module name, and changed test files and
manifests target themselves. Docs are ignored, and any changed code file with
no matching target falls back to the full suite.

```sh
tipple test affected                 # map and run the affected targets
tipple test affected --dry-run       # print the selected targets
tipple test affected --base main     # compare against a branch
```

`tipple test loop` adds a coverage-guided loop on top: each iteration runs the
tests and the coverage command, prints the uncovered line ranges for the files
just edited, and asks the `testgen` agent to close them. It stops when the
target is reached, tests fail, coverage stops improving, or the iteration limit
is hit.

```sh
tipple test loop --target 85 --max-iterations 3
```

`tipple test watch` keeps that idea on a timer: the first run is the normal
suite, and after each workspace change it reruns only the names that failed
last time through the runner's own filter (`cargo test --no-fail-fast -- <name>`,
`go test ./... -run`, `pytest -q -k`, `vitest -t`, `jest -t`). After a green
run, or when the runner has no name filter, the next change reruns the full
suite again.

```sh
tipple test watch --max-runs 5 --debounce-ms 500
```

See [commands.md](commands.md#tipple-test-affected) for every flag and
[quality.md](quality.md#test-generation-mode) for the `testgen` agent.

## Configuration

No dedicated section is needed. Pre-approve or block the tool through the
standard permission table:

```toml
[tools.permissions]
test_run = "allow"
```
