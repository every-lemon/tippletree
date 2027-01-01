# Runtime detection and toolchain wiring

TippleTree detects which language runtimes are installed on the machine, which
versions the project asks for, and which installed runtime satisfies each
request. Command-running tools then prepend the resolved toolchain to `PATH` so
`cargo test`, `npm install`, `pytest`, and `go build` use the project's
toolchain instead of whichever binary happens to be first on the shell's path.

## Installed runtimes

`scan_installed` looks in the usual version-manager directories under `HOME`:

| Manager | Directory | Runtime |
| --- | --- | --- |
| nvm | `~/.nvm/versions/node/*` | node |
| pyenv | `~/.pyenv/versions/*` | python |
| uv | `~/.local/share/uv/python/*` | python |
| rustup | `~/.rustup/toolchains/*` | rust |
| mise | `~/.local/share/mise/installs/<runtime>/*` | node, python, go, rust |

System `node`, `python3`, and `go` binaries on `PATH` are reported as `system`
entries with a placeholder version.

## Project requirements

| Project file | Runtime | Source |
| --- | --- | --- |
| `.nvmrc`, `.node-version` | node | file contents |
| `package.json` `engines.node` | node | engine range |
| `.python-version` | python | file contents |
| `pyproject.toml` `requires-python` | python | version range |
| `rust-toolchain.toml` `channel` | rust | toolchain channel |
| `go.mod` `go <version>` | go | go directive |

## Resolution and matching

`resolve_runtime` picks the newest installed runtime that satisfies the
requirement. Matching supports exact versions (`20.11.0`), prefixes (`20`),
ranges with `>=`, `^`, `~`, `<`, comma-separated ranges, and wildcards (`20.x`,
`20.*`). Unmatched requirements report the available versions in the reason.

## `runtime_detect` tool

The built-in `runtime_detect` tool (default permission `allow`) returns JSON:

```json
{
  "root": "/work/app",
  "installed": [
    {"runtime": "node", "version": "20.11.0", "source": "nvm", "bin_dir": "/home/u/.nvm/versions/node/v20.11.0/bin"}
  ],
  "requirements": [{"runtime": "node", "version": "20", "source": ".nvmrc"}],
  "resolutions": [
    {
      "runtime": "node",
      "requested": "20",
      "source": ".nvmrc",
      "resolved": "20.11.0",
      "reason": "matched 20.11.0 from nvm",
      "bin_dir": "/home/u/.nvm/versions/node/v20.11.0/bin"
    }
  ],
  "path_prepend": "/home/u/.nvm/versions/node/v20.11.0/bin:/usr/bin:/bin"
}
```

Pass `path` to inspect a workspace subdirectory.

`HOME` decides where the version-manager directories are read from and the
current process `PATH` is scanned for system binaries and used as the tail
of `path_prepend`; a `path` outside the workspace is rejected.

## Wiring into commands

`test_run`, `fix_build`, `package_add`, and `package_remove` call
`apply_toolchain_env` before spawning their runner, which sets `PATH` to the
resolved toolchain directories followed by the inherited path. A project with
an `.nvmrc` pinning node 20 therefore runs `npx vitest` with node 20 even when
the shell's default node is a different version.
