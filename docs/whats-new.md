# What's new in TippleTree 0.0.1-beta.1

TippleTree is a terminal coding agent built around a local repo-aware workflow:
it runs an agent loop with tools, keeps your settings and sessions in sync, and
stays usable offline with a demo provider.

This first beta is a full-feature preview. Highlights:

## Run and drive the agent

- `tipple` (TUI), `tipple chat`, and `tipple run` with streaming output, tool
  cards, permissions, subagents, hooks, compaction, and checkpoints.
- Fourteen built-in agents (`general`, `build`, `plan`, `explore`, `debug`,
  `review`, `test`, `docs`, `refactor`, `git`, `security`, `explain`, `perf`,
  `migrate`) plus your own agents and slash commands from `.tippletree/`.
- Providers: Anthropic, OpenAI-compatible, Gemini, Bedrock, Copilot, `ollama`,
  and `llamacpp`, with model fallback and `[roles]`/`[routing]` chains.

## Work in the repo

- Tools for shell, grep/glob, tree-sitter AST search and edits, LSP (hover,
  definition, rename, code actions), debugger (DAP), browser automation,
  notebooks, SQL/CSV, packages, test runners, coverage, lint, fix-build,
  snapshots, `patch`, and repo/hotspot maps.
- `tipple watch`, `bisect`, `testgen`, `upgrades`, `impact`, `semver`, `explain`,
  and `failure-log` for the day-to-day loop.
- `http_request` with saved requests, secret-referenced auth, redaction, and a
  local mock server.

## Stay safe

- Safeguard blocks offensive-security requests and checks network egress;
  safe mode and shell allowlists constrain untrusted repositories.
- Layered policy documents merge org, project, and user rules; secrets stay in
  the OS keychain, 1Password, or Bitwarden; the tool-call audit log is
  hash-chained.

## Keep history and collaborate

- Sessions with search, tags, pinning, folders, bookmarks, forks, diffs, and
  export to markdown, HTML, PDF, asciinema, and OpenAI/Anthropic formats.
- Git-remote sync and a self-hosted sync hub version records with conflict
  handling; team workspaces add roles and shared sessions/memory.
- `tipple dashboard`, `tipple health`, `tipple dashboard serve`, and an app
  server with a browser UI for live sessions and approvals.

## Know what changed

- See [CHANGELOG.md](../CHANGELOG.md) for the complete list and
  [the docs index](commands.md) for every command and flag.

Install the beta from a release archive or with `scripts/install.sh`; see
[install.md](install.md) for platforms, verification, and updates.
