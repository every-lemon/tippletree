# Agent teams

An agent team is a named roster of teammates the main agent orchestrates.
Unlike a one-shot `task` call, a teammate keeps its conversation between
dispatches, so the orchestrator can hand out work, follow up on a report, and
bring several teammates in at once.

Configure teams in `config.toml`:

```toml
[teams.review]
description = "review crew"

[[teams.review.members]]
name = "scout"
agent = "explore"
description = "maps the codebase"

[[teams.review.members]]
name = "critic"
agent = "reviewer"
description = "finds correctness bugs"
model = "claude-haiku-4-5"
max_turns = 6
```

Each member has:

| Key | Meaning |
| --- | --- |
| `name` | the name the orchestrator uses to address the teammate (unique per team) |
| `agent` | the agent type the teammate runs as: `general`, `explore`, `plan`, or any custom agent from `agents/*.md` (default `general`) |
| `description` | the teammate's role; shown in the roster and injected into its system prompt |
| `model` | optional model override for this teammate |
| `max_turns` | optional turn budget for this teammate |

## Tools

When at least one team is configured, the loop registers two tools:

- `team_task` — send a task to one named teammate:
  `{"team": "review", "member": "scout", "prompt": "map the auth flow"}`.
  The teammate's previous conversation is reused, so follow-up prompts build
  on its earlier report; pass `"reset": true` to start a fresh thread.
- `team_parallel` — run several teammates at once, capped by
  `subagents.max_parallel`:
  `{"team": "review", "tasks": [{"member": "scout", "prompt": "..."}, {"member": "critic", "prompt": "..."}]}`.
  Results come back in the order requested with per-member answers, turns,
  tokens, and cost; usage and cost are also folded into the parent turn.

Unknown team or member names return an error listing the valid names. Each
teammate runs under the same sandbox, permission, and safeguard rules as a
subagent, cannot spawn further subagents, and streams its events to the parent
tagged with its own id (`team-<member>-<n>`).

## Orchestrating a team from the CLI

Name the team in the system prompt and let the agent lead it:

```sh
tipple run --team review "audit the parser changes in this branch"
```

Configured teams can be inspected:

```sh
tipple team list           # roster for every team
tipple team list --json
tipple team show review    # members, agent types, models, turn budgets
```

`tipple config validate` flags empty teams, duplicate member names, and
zero-turn budgets.

## Orchestrator prompt

With teams configured, the system prompt carries the roster and tells the main
agent to dispatch work with `team_task` and `team_parallel`. When a team is
active (`--team <name>`), the prompt also identifies the main agent as that
team's orchestrator and includes the team description.
