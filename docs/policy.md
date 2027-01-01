# Policy presets and the tool-call audit log

TippleTree ships three policy presets that set a starting posture for tool
permissions, the Safeguard, and autonomous features. The preset is a baseline:
anything you set explicitly (for example `tools.permissions.write = "allow"`)
still wins.

```toml
[policy]
preset = "balanced"   # strict | balanced | yolo
```

| Preset | What it does |
| --- | --- |
| `strict` | every mutating or network tool asks first (`shell`, `write`, `edit`, `apply_patch`, `background_jobs`, `git_commit`, `pr_create`, `issue_create`), Safeguard runs in `strict` mode, subagents and auto-PR are turned off |
| `balanced` (default) | read-only tools run freely, mutating and network tools ask, Safeguard standard |
| `yolo` | tools run without asking; the Safeguard still blocks offensive security work |

Change it with the config command:

```sh
tipple config set policy.preset strict
tipple config set policy.preset yolo
tipple config validate
```

The preset is applied when the config is loaded (after profiles and project
overrides), so turning it back to `balanced` restores the plain defaults.

## Tool-call audit log

Every tool call the loop runs is appended to a JSONL file with the decision
that let it through:

- `allow` — the tool ran
- `ask` — the call paused for approval
- `deny` — the call was refused (safeguard, hook, or policy), with the reason

Entries carry a timestamp, the tool name, the decision, the session id, a
truncated JSON view of the arguments, and the denial reason when present.

```toml
[audit]
enabled = true                       # default true
path = ""                            # default <state dir>/audit/tool-calls.jsonl
```

Read the log:

```sh
tipple audit log                     # last 20 entries
tipple audit log --tail 100
tipple audit log --tool shell
tipple audit log --json
```

The file is append-only JSON lines, so it can be tailed or shipped to
whatever log pipeline you already have. Secrets are not filtered out of
argument summaries beyond the 240-character truncation, so keep the default
path inside the state directory.
