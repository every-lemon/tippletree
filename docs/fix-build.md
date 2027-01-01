# Fix-the-build loop

TippleTree ships a `fix_build` tool that runs the project's build check, lets
the project's own auto-fixer repair what it can, and repeats until the build
is clean, the error signature stops changing, or the attempt cap is reached.

## Detection

| Project marker | Build command | Auto-fixer |
| --- | --- | --- |
| `Cargo.toml` | `cargo check --workspace --all-targets` | `cargo fix --workspace --all-targets --allow-dirty --allow-staged` |
| `go.mod` | `go build ./...` | `gofmt -w .` |
| `tsconfig.json` | `npx tsc --noEmit` | `npx eslint . --fix` when an ESLint config is present |
| `pyproject.toml`, `ruff.toml`, `.ruff.toml` | `ruff check .` | `ruff check --fix .` |
| `package.json` only | `npm run build` | none |

`command` overrides the build command, `fix_command` overrides the auto-fixer,
and `path` runs the loop in a workspace subdirectory. When only `command` is
given the loop still runs, but without a fixer it stops after the first attempt
with `stopped: "no_fixer"`.

## Loop behaviour

1. Run the build command and collect error lines: Rust `error[E0425]: ...` and
   `error: could not compile ...`, TypeScript `file(line,col): error TS2322: ...`,
   Go `file.go:line:col: ...`, any line starting with `error `, and Ruff's
   `Found N errors` summary.
2. If the build passed and no error lines were found, stop with
   `stopped: "fixed"`.
3. If the error signature equals the previous attempt's signature, stop with
   `stopped: "no_progress"` instead of running the fixer again.
4. Otherwise run the auto-fixer once and repeat, up to `max_attempts`
   (default 3, clamped to 1-5), then stop with `stopped: "max_attempts"`.

The tool's default permission is `ask`, because the auto-fixer rewrites source
files.

## Result

```json
{
  "ok": true,
  "label": "cargo check",
  "build_command": "cargo check --workspace --all-targets",
  "fix_command": "cargo fix --workspace --all-targets --allow-dirty --allow-staged",
  "attempts": 2,
  "fixer_runs": 1,
  "error_count": 0,
  "remaining": [],
  "stopped": "fixed",
  "steps": [
    {"step": "build", "attempt": 1, "ok": false, "errors": 1, "tail": "..."},
    {"step": "fix", "attempt": 1, "ok": true, "tail": "..."},
    {"step": "build", "attempt": 2, "ok": true, "errors": 0, "tail": "..."}
  ]
}
```

`remaining` lists up to 30 error lines still present when the loop stops, and
the tool result is marked as an error whenever `ok` is false so a failing loop
is obvious in the transcript.

## Arguments

| Argument | Meaning |
| --- | --- |
| `command` | Build command override |
| `fix_command` | Auto-fix command override |
| `max_attempts` | Build attempts before stopping (1-5, default 3) |
| `path` | Subdirectory inside the workspace |
| `timeout_ms` | Per-command timeout, default 300000 ms (five minutes) |

A workspace that matches no build system returns `no build command detected`
and suggests passing `command`; a `path` outside the workspace is rejected
with `path must stay inside the workspace`.

Example:

```json
{"max_attempts": 3}
```

## Configuration

Pre-approve or block the tool through the standard permission table:

```toml
[tools.permissions]
fix_build = "ask"
```
