# Package manager tools

TippleTree ships first-class dependency tools so the agent adds and removes
packages through the project's own package manager instead of shelling out to
`cargo add` or `npm install` by hand.

## Tools

| Tool | Default permission | What it does |
| --- | --- | --- |
| `package_projects` | `allow` | Detect manifests, package managers, lockfiles, and declared dependencies |
| `package_add` | `ask` | Add a dependency with the detected package manager |
| `package_remove` | `ask` | Remove a dependency with the detected package manager |

### `package_projects`

Scans the workspace root and two directory levels below it (skipping `target`,
`node_modules`, `.git`, `venv`, `.venv`, `__pycache__`, `vendor`, and hidden
directories) and returns JSON with every detected project: `manager`,
`ecosystem`, `dir`, `manifest`, `lockfile`, and the declared `dependencies`
(`name`, `spec`, `section`).

| Manifest | Manager | Lockfile |
| --- | --- | --- |
| `Cargo.toml` | `cargo` | `Cargo.lock` |
| `package.json` | `pnpm` with `pnpm-lock.yaml`, `yarn` with `yarn.lock`, else `npm` | `pnpm-lock.yaml`, `yarn.lock`, `package-lock.json` |
| `pyproject.toml` / `uv.lock` | `uv` | `uv.lock` |
| `requirements.txt` (no `pyproject.toml`) | `pip` | `requirements.txt` |

Inputs: optional `project` (subdirectory relative to the workspace root) and
`ecosystem` to narrow the result. `ecosystem` accepts `cargo` (alias `rust`),
`npm` (aliases `node`, `javascript`, `typescript`), `pnpm`, `yarn`, `uv`, and
`pip` (alias `python`); anything else returns an `unsupported ecosystem`
error.

### `package_add` and `package_remove`

Both tools take `package` plus optional `project`, `ecosystem`, `dry_run`,
`confirm`, and `timeout_ms` (`package_add` also takes `dev`); the default
permission is `ask`, so every change surfaces a permission prompt.

- `package` (required) is validated as a package spec.
- `project` selects a workspace subdirectory; `ecosystem` picks the manager
  with the same names as `package_projects`, and the error lists the matching
  projects when more than one fits.
- `timeout_ms` is the manager timeout and defaults to 180000 (three minutes).
- `dev` (on `package_add`) adds the dependency to the development section;
  the pip row ignores it.

| Manager | Add | Add dev | Remove |
| --- | --- | --- | --- |
| `cargo` | `cargo add <spec>` | `cargo add --dev <spec>` | `cargo remove <name>` |
| `npm` | `npm install <spec>` | `npm install --save-dev <spec>` | `npm uninstall <name>` |
| `pnpm` | `pnpm add <spec>` | `pnpm add -D <spec>` | `pnpm remove <name>` |
| `yarn` | `yarn add <spec>` | `yarn add -D <spec>` | `yarn remove <name>` |
| `uv` | `uv add <spec>` | `uv add --dev <spec>` | `uv remove <name>` |
| `pip` | `pip install <spec>` then record the spec in `requirements.txt` | — | `pip uninstall -y <name>` then drop the line from `requirements.txt` |

Package specs are validated: empty specs, specs starting with `-` (flag
injection), whitespace, and shell metacharacters are rejected.

Two-step confirmation:

- `dry_run: true` returns the planned command and the manifest and lockfile it
  would touch without running anything.
- A call without `confirm: true` returns `needs_confirmation: true` and the same
  plan, and never starts the package manager.
- With `confirm: true` the tool runs the manager after the permission prompt is
  approved.

Lockfile handling:

- Before running, the manifest and lockfile are snapshotted in memory.
- On a non-zero exit the snapshotted files are restored byte-for-byte and newly
  created files such as a fresh lockfile are removed; the report lists them in
  `rolled_back`.
- On success the report lists `changed_files`, `created_files`,
  `lockfile_updated`, `exit_code`, and the trimmed manager `output`.
- For `pip`, a successful install appends the spec to `requirements.txt` unless
  the package is already listed, and a successful uninstall removes the matching
  lines.

Example call:

```json
{"package": "serde@1", "dry_run": true}
```

returns the plan `cargo add serde@1`; the same call with `"confirm": true` runs
it and reports whether `Cargo.toml` and `Cargo.lock` changed.

## Configuration

No dedicated configuration section is needed. Use the standard `[tools]`
permission table to pre-approve or block the tools:

```toml
[tools.permissions]
package_projects = "allow"
package_add = "allow"
package_remove = "deny"
```
