# Migrating from other agents

`tipple migrate` imports instruction files and configuration written for
Claude Code, Cursor, Codex, GitHub Copilot, or the generic `AGENTS.md`
convention into `TIPPLE.md` and `config.toml`. It is a dry run by default and
prints every action it would take.

## Usage

```sh
tipple migrate                 # dry run for this project
tipple migrate --apply         # write TIPPLE.md and config.toml
tipple migrate --global --apply  # import from ~/.claude, ~/.codex into the global config
tipple migrate --force --apply   # overwrite existing sections and values
tipple migrate --json
```

## Sources

Project mode reads, from the workspace root:

| Source | Destination |
| --- | --- |
| `CLAUDE.md`, `CLAUDE.local.md`, `.claude/CLAUDE.md` | `TIPPLE.md` |
| `AGENTS.md` | `TIPPLE.md` |
| `.cursorrules`, `.cursor/rules/*.mdc` | `TIPPLE.md` |
| `.github/copilot-instructions.md`, `.github/instructions/*.md` | `TIPPLE.md` |
| `.codex/config.toml`, `codex.toml` | `config.toml` |

Global mode (`--global`) reads `~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md`,
`~/.config/tippletree/AGENTS.md`, `~/.cursorrules`, and `~/.codex/config.toml`,
and writes `~/.config/tippletree/TIPPLE.md` and `config.toml`.

Each instruction file becomes a `## Imported from <path>` section appended to
`TIPPLE.md`. Content already present in `TIPPLE.md` is skipped, so re-running
the command is safe. `--force` replaces the destination content instead of
appending.

## Codex config mapping

| Codex key | TippleTree |
| --- | --- |
| `model` | `general.default_model` |
| `model_provider` | `general.default_provider` |
| `mcp_servers.<name>` (`command`, `args`, `env`, `url`, `http_headers`) | `[mcp.<name>]` |

Existing values in `config.toml` are kept unless `--force` is passed, and
unmapped Codex keys are reported as skipped. Environment values of MCP
servers are copied into `[mcp.<name>] env` but never printed in the report.
