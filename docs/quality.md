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
| `Cargo.toml` | `cargo llvm-cov --workspace --json --summary-only` | stdout JSON |
| `go.mod` | `go test ./... -coverprofile=coverage.out` | `coverage.out` |
| `package.json` / ESLint config | `npm test -- --coverage --coverageReporters=json-summary` | `coverage/coverage-summary.json` |
| Python project | `pytest --cov --cov-report=json` | `coverage.json` |

The result reports overall `percent` and up to 100 per-file entries sorted
from least to most covered. Missing runners surface their install error and
the exact command that was tried.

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
```

| Key | Meaning |
| --- | --- |
| `tools.lint.auto_after_edit` | append lint issues to edit tool results |
| `tools.lint.command` | optional lint command override (`command = "npm run lint"`) |
| `tools.lint.timeout` | milliseconds before the linter is stopped |
| `tools.coverage.command` | optional coverage command override |
| `tools.coverage.timeout` | milliseconds before the coverage run is stopped |
