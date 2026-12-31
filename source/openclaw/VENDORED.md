# Vendored upstream: openclaw (subset)

- Upstream: https://github.com/openclaw/openclaw
- Branch: main
- Commit: a20729eb98ea0fa045c374f628720d9c69791e13
- Vendored: 2026-12-31
- License: MIT (see `LICENSE`; upstream `THIRD_PARTY_NOTICES.md` is included)

## Why this is a subset

The full upstream tree is ~23 GB, far beyond what can be pushed to GitHub
(GitHub rejects pushes over 2 GB and keeps repositories under 5 GB). Only the
packages relevant to Tippletree's gateway/protocol and provider work are
checked out from the exact commit above.

## Included

- `packages/agent-core/`
- `packages/llm-core/`
- `packages/gateway-protocol/`
- `packages/ai/`
- `packages/model-catalog-core/`
- `packages/net-policy/`
- `packages/retry/`
- `packages/terminal-core/`
- `packages/tool-call-repair/`
- `crates/` — the workspace's Rust crates (`openclaw-gateway-client`,
  `openclaw-iroh-ffi`, `openclaw-iroh-node`, `openclaw-node-host`) with the
  workspace `Cargo.toml` / `Cargo.lock`
- Root metadata needed for context: `README.md`, `LICENSE`, `package.json`,
  `pnpm-workspace.yaml`, and the other root docs/config files

## Excluded

Everything else in the repository: `apps/`, `extensions/`, `ui/`, `src/`,
`docs/`, `test/`, `scripts/`, `security/`, `skills/`, and the remaining
packages. Check them out from the upstream commit above when needed.

Read-only reference snapshot. Do not modify files in this directory and do not
add it to the Cargo workspace.
