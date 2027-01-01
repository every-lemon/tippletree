# Repository health dashboard

`tipple health` (and the `repo_health` tool) summarises the health of one or
more repositories so the agent and the person can spot what needs attention.

| Section | What it reports |
| --- | --- |
| Tests | Test files and cases per language (Rust `#[test]`/`#[tokio::test]`, JS/TS `it(`/`test(`, Python `def test_`, Go `func Test`) |
| Coverage | Detected coverage runner plus any existing report (`coverage/coverage-summary.json`, `coverage.json`, `coverage.out`, `lcov.info`) with overall percentage |
| Dependencies | Declared dependency count per manifest (`Cargo.toml`, `package.json`, `pyproject.toml`, `requirements.txt`, `go.mod`), newest lockfile and its age in days, and whether the lockfile is older than 90 days |
| Issues | Open issue count and up to five recent titles from `gh issue list`; reported unavailable when `gh` is missing or unauthenticated, or skipped with `--no-issues` |
| Hotspots | Files with the highest churn × size score from `git log` over the window (default 90 days) |

## Commands

```sh
tipple health
tipple health --json
tipple health repo-a repo-b --html > health.html
tipple health --days 30 --limit 5 --no-issues
```

`--html` renders a self-contained dashboard with one card per repository, so
several repositories can be compared side by side. `--json` emits the report
object for one repository or an array for several.

## Tool

The `repo_health` tool takes `days`, `limit`, and `skip_issues` and returns the
same report as JSON, so the agent can inspect test coverage, dependency
freshness, open issues, and hotspots before planning changes.
