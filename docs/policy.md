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
tipple audit-log                     # last 20 entries
tipple audit-log --tail 100
tipple audit-log --tool shell
tipple audit-log --json
```

The file is append-only JSON lines, so it can be tailed or shipped to
whatever log pipeline you already have. Secrets are not filtered out of
argument summaries beyond the 240-character truncation, so keep the default
path inside the state directory.

## Permission rules as code

`[[policy.rules]]` lets the repo or user config allow or deny specific paths
and commands, independently of the preset:

```toml
[[policy.rules]]
name = "no-private-keys"
action = "write"          # read | write | exec
pattern = "**/*.pem"
decision = "deny"         # allow | deny
reason = "private keys must stay untouched"

[[policy.rules]]
action = "write"
pattern = "src/**"
decision = "allow"

[[policy.rules]]
action = "exec"
pattern = "git push*"
decision = "deny"
```

| Field | Meaning |
| --- | --- |
| `action` | `read` (read, grep, glob, ls, notebook reads, ast_edit previews), `write` (write, edit, apply_patch, patch, notebook writes and execute, ast_edit writes), or `exec` (shell, background_jobs) |
| `pattern` | glob over the target: a workspace-relative path for `read`/`write`, or the command string for `exec` |
| `decision` | `allow` or `deny` |
| `name` | optional rule label used in messages and the dry run |
| `reason` | optional explanation printed with the decision |

Rules are evaluated for every read, write, and exec tool call. A matching
`deny` rule always wins over a matching `allow` rule; when no rule matches, the
normal permission defaults apply. Paths are normalized against the workspace
root (so `./src/../src/lib.rs` and `/abs/path/to/workspace/src/lib.rs` both
match `src/**`). Invalid rules are reported by `tipple config validate`.

Dry-run an action against the configured rules:

```sh
tipple policy check write certs/server.pem
tipple policy check exec "git push origin main"
tipple policy check read src/lib.rs --json
```

The output names the decision, the matched rule and its reason, so you can
confirm a rule set before a session runs:

```
decision: deny
rule: no-private-keys (write **/*.pem)
reason: private keys must stay untouched
target: certs/server.pem
```
