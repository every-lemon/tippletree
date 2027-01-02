# Examples and templates

The [examples/](../examples/README.md) folder in the repository carries
ready-made files you can copy into a project or your global config directory.
Each file matches the path TippleTree reads it from, so an example can be
copied as-is.

## Project files

- [examples/TIPPLE.md](../examples/TIPPLE.md) — project instructions to copy
  to `TIPPLE.md`: overview, commands, conventions, commit style, and the
  `tipple conventions` block. See [agents.md](agents.md) for how TIPPLE.md
  joins the system prompt.
- [examples/tippletree/env.md](../examples/tippletree/env.md) — environment
  recipes for setup, test, lint, and dev servers, copied to
  `.tippletree/env.md`. Run them with `tipple env run <name>`; see
  [env.md](env.md).
- [examples/tippletree/repos.toml](../examples/tippletree/repos.toml) — a
  multi-repository workspace manifest, copied to `.tippletree/repos.toml`. It
  names each repository and its path relative to the workspace, plus the branch
  `tipple multi` checks out before running a prompt. `tipple multi --list`
  prints the resolved entries; see
  [commands.md](commands.md#workspace-manifest) for every manifest key.
- [examples/.tipple/review.md](../examples/.tipple/review.md) — a repository
  review checklist. Checkbox, bullet, and numbered lines become numbered
  review items, one per line; `tipple checklist` prints the active items. See
  [review.md](review.md).
- [examples/snippets/aurora.theme.toml](../examples/snippets/aurora.theme.toml)
  — a custom TUI theme, copied to `.tippletree/themes/aurora.toml` and
  selected with `--theme aurora`.

## Agents, commands, skills, and snippets

- [examples/tippletree/agents/reviewer.md](../examples/tippletree/agents/reviewer.md)
  — a read-only review agent with a tool allowlist and denied shell, copied
  to `.tippletree/agents/reviewer.md`. Select it with
  `tipple run --agent reviewer` or `/agent reviewer`.
- [examples/tippletree/agents/docs-writer.md](../examples/tippletree/agents/docs-writer.md)
  — a subagent that updates README, docs, and CHANGELOG entries.
- [examples/tippletree/commands/review.md](../examples/tippletree/commands/review.md)
  — a slash command template that switches to the `reviewer` agent and
  expands `$1` and `$ARGUMENTS`.
- [examples/tippletree/commands/test-gaps.md](../examples/tippletree/commands/test-gaps.md)
  — a slash command that runs as the built-in `test` agent.
- [examples/tippletree/commands/explain-module.md](../examples/tippletree/commands/explain-module.md)
  — a plain-language explanation command.
- [examples/tippletree/skills/release-notes/SKILL.md](../examples/tippletree/skills/release-notes/SKILL.md)
  — a skill that drafts a changelog entry from the commits since the last
  tag, runnable with `/skill release-notes`.
- [examples/tippletree/snippets/security-audit.md](../examples/tippletree/snippets/security-audit.md)
  — a prompt snippet (`/snippet security-audit <path>`).

See [agents.md](agents.md) for the frontmatter fields of agents and commands,
[plugins.md](plugins.md) for skill layout, and [configuration.md](configuration.md)
for where each folder is loaded from.

## HTTP service

- [examples/serve-headless.md](../examples/serve-headless.md) — a walkthrough
  for `tipple serve --web` as a headless HTTP job service: start the server
  with a fixed token, queue a task with `POST /tasks`, and follow it through
  `GET /tasks/<id>` or the `/tasks/<id>/events` SSE stream. See
  [web-ui.md](web-ui.md#headless-tasks) for the full route table.
- [examples/dashboard-serve.md](../examples/dashboard-serve.md) — a walkthrough
  for a self-hosted, token-authenticated dashboard: start
  `tipple dashboard serve`, sign in for the `tipple_dashboard` session cookie,
  probe the unauthenticated `/healthz` endpoint, and call the `/api/*` routes
  with the cookie, bearer token, or header. See
  [dashboard.md](dashboard.md) for the data model and team roles.
- [examples/multi-repo.md](../examples/multi-repo.md) — a walkthrough for
  multi-repository orchestration: define a workspace in
  `.tippletree/repos.toml`, run one prompt across the repositories with
  `tipple multi`, and review the outcomes in the combined
  `tipple dashboard` report. See [commands.md](commands.md#tipple-multi) for
  every flag.

## Global config

- [examples/config.toml](../examples/config.toml) — every `config.toml`
  section and key with its default, commented out. Copy it to
  `$XDG_CONFIG_HOME/tippletree/config.toml` and uncomment what you need, or
  run `tipple init --global` for a minimal starter file. Every section is
  described in [configuration.md](configuration.md).
- [examples/snippets/aurora.theme.toml](../examples/snippets/aurora.theme.toml)
  — the same custom theme example, ready to copy beside other themes.
- [examples/snippets/pre-tool-use-deny-env.sh](../examples/snippets/pre-tool-use-deny-env.sh)
  — a `pre_tool_use` hook that blocks writes to `.env` files; register it
  under `[[hooks.entries]]` as shown in [hooks.md](hooks.md).
- [examples/snippets/permission-decision-guard.sh](../examples/snippets/permission-decision-guard.sh)
  — a `permission_decision` hook that answers `allow` for read-only shell
  commands (`git status`, `git diff`, `ls`, `cat`) and `deny` for destructive
  ones (`rm -rf`, `git reset --hard`, `git push --force`) before the approval
  gate; register it under `[[hooks.entries]]` with `matcher = "shell"` as
  shown in [hooks.md](hooks.md).
- [examples/snippets/shell-hook.bash](../examples/snippets/shell-hook.bash) —
  a shell profile line that records failed terminal commands so
  `tipple fix-last` can explain them.

## Scaffolding

`tipple init` creates the same layout with starter files:

```sh
tipple init              # .tippletree/{agents,commands,skills,memory.md,env.md} and TIPPLE.md
tipple init --force      # overwrite the starter files
tipple init --global     # global config directory with TIPPLE.md and config.toml
```

Use the examples here when you want a worked template instead of an empty
scaffold.
