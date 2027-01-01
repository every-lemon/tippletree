# Dependency upgrades

`tipple upgrades` proposes package upgrades for Cargo, npm, Python, and Go
projects, groups them by risk, and can apply them with tests.

## Proposals

Each detected ecosystem is queried with its own tool:

| Project marker | Command | Parsed output |
| --- | --- | --- |
| `Cargo.toml` | `cargo update --dry-run` | `Updating`/`Upgrading` lines |
| `package.json` | `npm outdated --json` | npm outdated JSON |
| `pyproject.toml`, `requirements.txt`, `setup.py`, `setup.cfg` | `pip list --outdated --format json` | pip outdated JSON |
| `go.mod` | `go list -u -m -json all` | module JSON stream with `Update` |

Every proposal carries the current and target version, the ecosystem, and a
classification:

- **safe**: patch upgrades, and minor upgrades for 1.0+ packages.
- **risky**: major upgrades, and minor upgrades of `0.x` packages.

Each proposal also includes a `changelog` object (a link to the package's
changelog/versions page and a summary such as `Minor upgrade 1.2.0 -> 1.3.0;
new features, backward compatible`) and an `advisories` list matched from the
dependency audit (id, title, severity, fixed version).

```sh
tipple upgrades
tipple upgrades --json
tipple upgrades --package serde
```

Missing package managers or failed queries are reported under `warnings`
instead of aborting.

## Applying upgrades

`tipple upgrades --apply` applies the safe upgrades, then runs the relevant
test suite for each touched ecosystem:

| Ecosystem | Update command | Test command |
| --- | --- | --- |
| cargo | `cargo update -p <name> --precise <target>` | `cargo test --workspace` |
| npm | `npm install <name>@<target>` | `npm test` |
| python | `pip install <name>==<target>` | `pytest` |
| go | `go get <name>@<target>` | `go test ./...` |

```sh
tipple upgrades --apply
tipple upgrades --apply --all
tipple upgrades --apply --package serde
```

`--all` includes risky upgrades. The result lists each update with its
command and outcome, and each test run, exiting non-zero when any update or
test fails. `--json` emits the structured report, and `--timeout <ms>` overrides
the default 240-second per-command timeout.
