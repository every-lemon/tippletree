# Toolchain bootstrap

TippleTree ships a `toolchain_bootstrap` tool that checks for the core
language toolchains on `PATH` and offers to install any that are missing, so a
fresh machine can be made ready without the agent guessing at setup commands.

## Detection

| Runtime | Binaries checked | Installer |
| --- | --- | --- |
| `rust` | `cargo`, `rustc` | rustup: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh -s -- -y --profile minimal` |
| `node` | `node`, `npm` | nvm: install script then `nvm install --lts` |
| `python` | `python3`, `uv` | uv: install script then `uv python install 3.12` |
| `go` | `go` | Go 1.22.4 tarball unpacked into `~/.local/go` |

A runtime is reported as present only when every binary it needs is on `PATH`;
otherwise the missing binaries are listed.

## `toolchain_bootstrap` tool

Default permission is `ask`. The tool is two-step like the package manager
tools:

- Without `confirm: true` (or with `dry_run: true`) it returns the plan and
  never spawns an installer:

```json
{
  "dry_run": true,
  "needs_confirmation": true,
  "present": ["rust"],
  "missing": ["node", "python", "go"],
  "plan": [
    {"runtime": "node", "label": "Node.js (node, npm)", "present": false, "missing": ["npm"], "command": "...", "notes": "..."}
  ]
}
```

- With `confirm: true` and an approved permission prompt it runs the selected
  installers one at a time, reports each `exit_code` and a 4,000-character
  output tail, then re-checks `PATH` and reports `installed_now` and
  `still_missing`.

## Arguments

| Argument | Meaning |
| --- | --- |
| `runtime` | `rust`, `node`, `python`, `go`, `missing` (default), or `all` |
| `dry_run` | Return the plan without running anything |
| `confirm` | Must be `true` to run the installers |
| `path` | Working directory for the installers (workspace subdirectory) |
| `timeout_ms` | Per-installer timeout, default 600000 ms (ten minutes) |

An unknown `runtime` returns an error starting with `unknown runtime` that
names the valid choices (`rust`, `node`, `python`, `go`, `missing`, `all`), and a
`path` outside the workspace is rejected with `path must stay inside the
workspace`.

With the default `missing` selection, runtimes that are already installed are
skipped, so the plan only covers what the machine lacks. Installers that add
new directories to `PATH` (rustup's `~/.cargo/bin`, nvm, uv's managed
Pythons) are picked up by `runtime_detect` in a fresh shell; the Go tarball
unpacks to `~/.local/go`, which `runtime_detect` does not scan, so add
`~/.local/go/bin` to `PATH` yourself. The result carries a note saying so.

## Configuration

Pre-approve or block the tool through the standard permission table:

```toml
[tools.permissions]
toolchain_bootstrap = "ask"
```
