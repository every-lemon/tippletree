# Environment recipes

Environment recipes describe how to set up, build, test, and run a repository
in a single checked-in file, `.tippletree/env.md`. TippleTree loads the nearest
recipe file from the workspace or an ancestor directory, lists the recipes in
the agent system prompt, and exposes them through `tipple env`.

## File format

Recipes are level-2 markdown headings. Text under a heading becomes the recipe
description, and each fenced code block is one shell step. Multiple code
blocks in a section run in order.

```markdown
# Environment recipes

## Setup
Install dependencies before building.

```sh
npm ci
```

## Test
Run unit tests and lint.

```sh
npm test
```
```

Sections with no code blocks are ignored. Recipe lookup is
case-insensitive. Limits: at most 32 recipes, descriptions are truncated to
240 characters, and code blocks longer than 2000 characters are skipped with a
warning. The file is plain markdown, so it is readable in any editor or forge.

## Agent context

When a recipe file is present, the system prompt receives a compact list of the
recipes, their descriptions, and the first command of each, for example:

```
Environment recipes from /repo/.tippletree/env.md:
- Setup: Install dependencies before building. `npm ci`
- Test: Run unit tests and lint. `npm test`
```

The agent can then run the matching command with the shell tool, or ask for
`tipple env run <name>`.

## CLI

```sh
tipple env list
tipple env show test
tipple env run test
tipple env run test --dry-run
```

- `tipple env` (or `tipple env list`) prints every recipe with its description,
  first command, and step count.
- `tipple env show <name>` prints one recipe's description and full commands.
- `tipple env run <name>` runs each step with `bash -lc` in the workspace and
  stops at the first failing step with its exit code. `--dry-run` prints the
  commands without running them.

`tipple init` creates `.tippletree/env.md` with empty `Setup` and `Test`
templates alongside `.tippletree/memory.md`. A worked multi-recipe example
lives at `examples/tippletree/env.md`; see [examples.md](examples.md).

## Container environments

For a repository that should run shell tools inside Docker, add
`.tippletree/environment.toml` next to `env.md`. It defines the image,
Dockerfile, existing container, or docker compose service plus the workspace
mount and timeout; see [configuration.md](configuration.md) for every key.
The `shell` tool starts a task container on first use and removes it when the
task ends, and `tipple container status` / `tipple container run` do the same
from the CLI. See [container.md](container.md).

## Related docs

- [Configuration reference](configuration.md)
- [Command reference](commands.md)
- [Agents and instructions](agents.md)
