# TippleTree examples

Ready-made templates you can copy into a repository or your global config
directory. Paths match where TippleTree reads each file, so a folder can be
copied as-is.

| Example | Copy to | What it shows |
| --- | --- | --- |
| [TIPPLE.md](TIPPLE.md) | `TIPPLE.md` | Project instructions: overview, commands, conventions, commit style, and the `tipple conventions` block |
| [tippletree/env.md](tippletree/env.md) | `.tippletree/env.md` | Environment recipes for setup, test, lint, and dev servers (`tipple env run <name>`) |
| [tippletree/repos.toml](tippletree/repos.toml) | `.tippletree/repos.toml` | A multi-repository workspace manifest for `tipple multi` |
| [serve-headless.md](serve-headless.md) | read as a walkthrough | Queue headless tasks through `tipple serve --web` and its `/tasks` HTTP routes |
| [dashboard-serve.md](dashboard-serve.md) | read as a walkthrough | Run the token-authenticated `tipple dashboard serve` UI and query its `/api/*` and `/healthz` endpoints |
| [multi-repo.md](multi-repo.md) | read as a walkthrough | Run one prompt across several repositories from `.tippletree/repos.toml` and review them in the combined dashboard |
| [tippletree/agents/reviewer.md](tippletree/agents/reviewer.md) | `.tippletree/agents/reviewer.md` | A read-only review agent with a tool allowlist and denied shell |
| [tippletree/agents/docs-writer.md](tippletree/agents/docs-writer.md) | `.tippletree/agents/docs-writer.md` | A subagent that updates docs and changelog entries |
| [tippletree/commands/review.md](tippletree/commands/review.md) | `.tippletree/commands/review.md` | A slash command template with `$1` and `$ARGUMENTS` |
| [tippletree/commands/test-gaps.md](tippletree/commands/test-gaps.md) | `.tippletree/commands/test-gaps.md` | A slash command that runs as the built-in `test` agent |
| [tippletree/commands/explain-module.md](tippletree/commands/explain-module.md) | `.tippletree/commands/explain-module.md` | A plain-language explanation command |
| [tippletree/skills/release-notes/SKILL.md](tippletree/skills/release-notes/SKILL.md) | `.tippletree/skills/release-notes/SKILL.md` | A runnable skill (`/skill release-notes`) |
| [tippletree/snippets/security-audit.md](tippletree/snippets/security-audit.md) | `.tippletree/snippets/security-audit.md` | A prompt snippet (`/snippet security-audit <path>`) |
| [.tipple/review.md](.tipple/review.md) | `.tipple/review.md` | A repository review checklist |
| [config.toml](config.toml) | `~/.config/tippletree/config.toml` | Every `config.toml` section and key, commented with defaults |
| [snippets/shell-hook.bash](snippets/shell-hook.bash) | shell profile | Record failed terminal commands for `tipple fix-last` |
| [snippets/pre-tool-use-deny-env.sh](snippets/pre-tool-use-deny-env.sh) | `~/.config/tippletree/hooks/` | A `pre_tool_use` hook that blocks writes to `.env` files |
| [snippets/permission-decision-guard.sh](snippets/permission-decision-guard.sh) | `~/.config/tippletree/hooks/` | A `permission_decision` hook that auto-allows read-only shell commands and denies destructive ones |
| [snippets/aurora.theme.toml](snippets/aurora.theme.toml) | `.tippletree/themes/aurora.toml` | A custom TUI theme |

Start from the scaffold instead:

```sh
tipple init            # creates .tippletree/ and TIPPLE.md in this repository
tipple init --global   # creates the global config directory and config.toml
```

See [docs/examples.md](../docs/examples.md) for a walkthrough of each file and
where it is loaded from.
