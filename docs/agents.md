# Agents and custom commands

TippleTree loads user-defined agents and slash commands from markdown files in
the config directory and in the current workspace. Project files override
global files with the same name; duplicate names in one directory, malformed
frontmatter, and unreadable files are reported as warnings and skipped instead
of crashing.

## Agents

Agent files live in:

- `$XDG_CONFIG_HOME/tippletree/agents/*.md` (default `~/.config/tippletree/agents/`)
- `.tippletree/agents/*.md` in the workspace (project wins over global)

Each file has YAML frontmatter and a system prompt body:

```markdown
---
name: reviewer
description: Reviews changes for correctness and style
model: claude-sonnet-4-5
provider: anthropic
tools: [read, grep, git]
mode: primary
permissions:
  shell: deny
---
You review code changes. Focus on correctness, regressions, and tests.
```

| Field | Required | Meaning |
| --- | --- | --- |
| `name` | no | agent name; defaults to the file stem; letters, digits, `-`, `_` only |
| `description` | no | shown in listings and pickers |
| `model` | no | default model when this agent is selected |
| `provider` | no | default provider when this agent is selected |
| `tools` | no | comma/inline list of tool names to expose (default: all allowed by policy) |
| `mode` | no | `primary` or `subagent` (default `subagent`) |
| `permissions` | no | per-tool `allow` / `ask` / `deny` overrides |

The body is appended to the system prompt. Built-in agents are `general`
(full access), `plan` (read-only planning), and `explore` (read-only
exploration).

Manage and inspect agents:

```sh
tipple agent list
tipple agent show reviewer
```

`tipple run --agent reviewer`, `tipple chat` (`/agent reviewer`), and the TUI
agent picker all resolve from these custom agents plus the built-ins. When an
agent specifies `model`/`provider`, they become the defaults for that agent
unless overridden by CLI flags or a slash command.

## Custom slash commands

Command files live in:

- `$XDG_CONFIG_HOME/tippletree/commands/*.md`
- `.tippletree/commands/*.md` in the workspace (project wins over global)

```markdown
---
description: Review a file or change
agent: reviewer
model: claude-sonnet-4-5
---
Review $1 carefully. Full request: $ARGUMENTS
```

| Field | Required | Meaning |
| --- | --- | --- |
| `name` | no | command name; defaults to the file stem and drops a leading `/` |
| `description` | no | shown in the TUI slash palette and listings |
| `agent` | no | switch to this agent for the invocation |
| `model` | no | use this model for the invocation |

The body is the prompt template. `$ARGUMENTS` expands to the full argument
text and `$1` … `$9` expand to individually split arguments (quoted arguments
are kept together). Command names use letters, digits, `-`, and `_`.

Commands work everywhere:

- TUI: they appear in the slash-command palette and in `/name args` input.
- Chat: `/review src/main.rs` resolves the template, applies any `agent` or
  `model` frontmatter, and sends the expanded prompt.
- One-shot CLI: `tipple run /review src/main.rs`.

Unknown command names and missing arguments report a clear usage error. Bad
frontmatter, duplicate names within a directory, and unreadable files produce
warnings with the file path and are skipped.
