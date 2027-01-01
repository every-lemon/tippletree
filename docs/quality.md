# Lint and coverage loops

TippleTree ships `lint` and `coverage` tools that run the project's own lint
and coverage tooling and return structured results, so the agent can fix
issues and re-run until clean.

## `lint` tool

The built-in `lint` tool (default permission `allow`) auto-detects the linter
for the workspace:

| Project marker | Linter command | Parsed format |
| --- | --- | --- |
| `Cargo.toml` | `cargo clippy --message-format=json --quiet` | Cargo JSON messages |
| ESLint config (`eslint.config.*`, `.eslintrc*`) | `npx eslint . --format json` | ESLint JSON |
| `pyproject.toml`, `setup.py`, `setup.cfg`, `requirements.txt`, `ruff.toml` | `ruff check --output-format json .` | ruff JSON |
| `go.mod` | `go vet ./...` | `file:line:column: message` text |

The result is JSON with `ok`, `tool`, `count`, `errors`, `warnings`, and up to
200 `issues` carrying `file`, `line`, `column`, `level`, `code`, and
`message`. A configured or per-call `command` overrides auto-detection and is
parsed as `file:line:column: message` text.

## `coverage` tool

The built-in `coverage` tool (default permission `allow`) detects the coverage
runner and summarises line coverage:

| Project marker | Command | Artifact |
| --- | --- | --- |
| `Cargo.toml` | `cargo llvm-cov --workspace --json` | stdout JSON |
| `go.mod` | `go test ./... -coverprofile=coverage.out` | `coverage.out` |
| `package.json` / ESLint config | `npm test -- --coverage --coverageReporters=json-summary` | `coverage/coverage-summary.json` |
| Python project | `pytest --cov --cov-report=json` | `coverage.json` |

The result reports overall `percent` and up to 100 per-file entries sorted
from least to most covered. Each file carries `gaps`: inclusive uncovered
line ranges (`[[start, end], ...]`) read from llvm-cov segments, coverage.py
`missing_lines`, or zero-count Go cover blocks (jest summaries have no
per-line data, so their `gaps` stay empty). A configured or per-call `command`
override is parsed automatically as llvm-cov JSON, coverage.py JSON, jest
summary JSON, or a Go cover profile. Missing runners surface their install
error and the exact command that was tried.

## Test-generation mode

`testgen` is a built-in agent mode for writing tests for existing code. Its
prompt tells the model to read the uncovered code paths, add or update test
files only, match the project's test framework, run the tests, and never
change production source files. Select it with `tipple run --agent testgen`,
`/agent testgen` in chat and the TUI, `--agent testgen` on `tipple serve`, or
as a subagent type.

`tipple testgen` drives the mode from coverage data: it runs the coverage
tool, skips test files, ranks the lowest-coverage source files by percent,
attaches their uncovered line ranges, and sends that gap report to the
`testgen` agent. The agent edits tests and verifies them; the command then
re-runs coverage and prints the before/after score plus any files whose
coverage improved. `--target <pct>` makes the command exit non-zero when the
target is missed, `--top <n>` and path substrings narrow the file set, and
`--dry-run` prints the plan and prompt without calling a model.

## `dependency_audit` tool

The built-in `dependency_audit` tool (default permission `allow`) detects the
project's dependency auditor and reports known vulnerabilities:

| Project marker | Audit command | Parsed format |
| --- | --- | --- |
| `Cargo.toml` | `cargo audit --json` | RustSec advisory JSON |
| `package.json` | `npm audit --json` | npm audit v1 and v2 JSON |
| `pyproject.toml`, `setup.py`, `setup.cfg`, `requirements.txt` | `pip-audit --format json` | pip-audit JSON |
| `--command` or `[tools.audit] command` | custom | exit status plus raw output |

The result is JSON with `ok`, `tool`, `ecosystem`, `count`, `severity_counts`,
`truncated`, and up to 200 `findings` carrying `id`, `package`, `version`,
`severity`, `title`, `fixed`, `url`, and `direct`, sorted from most to least
severe. `ok` is false whenever findings are reported. Missing auditors
surface their install error and the command that was tried.

With `[tools.audit] auto_after_edit = true`, the agent loop runs the
`dependency_audit` tool after an edit touches a dependency manifest
(`Cargo.toml`, `Cargo.lock`, `package.json`, `package-lock.json`,
`pyproject.toml`, `requirements.txt`, `go.mod`, ...) and appends an `[audit]`
section with the findings to the edit result.

`tipple audit` (plus chat/TUI `/audit`) prints the same report; `--fix` runs
the ecosystem fixer (`npm audit fix`, `cargo audit fix`).

## Automatic lint loop

With `[tools.lint] auto_after_edit = true`, the agent loop runs the `lint` tool
after `write`, `edit`, and `apply_patch` calls and appends a `[lint]` section
to the edit result whenever issues are reported. The agent then sees the
issues inline and can fix them in its next step. The default is `false`.

## Configuration

```toml
[tools.lint]
auto_after_edit = true
command = ""
timeout = 120000

[tools.coverage]
command = ""
timeout = 120000

[tools.audit]
auto_after_edit = false
command = ""
timeout = 180000
```

| Key | Meaning |
| --- | --- |
| `tools.lint.auto_after_edit` | append lint issues to edit tool results |
| `tools.lint.command` | optional lint command override (`command = "npm run lint"`) |
| `tools.lint.timeout` | milliseconds before the linter is stopped |
| `tools.coverage.command` | optional coverage command override |
| `tools.coverage.timeout` | milliseconds before the coverage run is stopped |
| `tools.audit.auto_after_edit` | append `[audit]` findings to edits that touch dependency manifests |
| `tools.audit.command` | optional dependency audit command override |
| `tools.audit.timeout` | milliseconds before the audit run is stopped |
