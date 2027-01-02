# Policy presets and the tool-call audit log

Tipple ships three policy presets that set a starting posture for tool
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

Change it with `tipple policy set-preset`, which prints what the switch
changes before writing it (tool permissions, safeguard mode, subagents and
auto-PR) and updates the project `.tippletree/policy.toml` when that file sets
a preset:

```sh
tipple policy set-preset strict
# preset: balanced -> strict
# tools.permissions.apply_patch: unset -> ask
# tools.permissions.background_jobs: unset -> ask
# tools.permissions.edit: unset -> ask
# tools.permissions.git_commit: unset -> ask
# tools.permissions.issue_create: unset -> ask
# tools.permissions.pr_create: unset -> ask
# tools.permissions.shell: unset -> ask
# tools.permissions.write: unset -> ask
# safeguard.mode: standard -> strict
# subagents.enabled: true -> false
# auto_pr.enabled: true -> false
# wrote /home/me/.tippletree/config/config.toml
```

`--json` emits the same report as `preset`, `target`, `layer`, and `changes`.
The config command sets the value without showing the diff:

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
tipple audit-log search --tool shell --since 2h --json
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
action = "write"          # read | write | exec | net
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
| `action` | `read` (read, grep, glob, ls, notebook reads, ast_edit previews, read-only git tools), `write` (write, edit, apply_patch, patch, notebook writes and execute, ast_edit writes, and the path arguments of git tools), `exec` (shell, background_jobs, the git tools matched by their equivalent `git …` command, and the `command` override of `lint`, `coverage`, `dependency_audit`, `test_run` and `fix_build`), or `net` (the host of an `http_request` or `web_fetch` URL; see Network allowlist below) |
| `pattern` | glob over the target: a workspace-relative path for `read`/`write`, the command string for `exec`, or a lowercased host pattern for `net` |
| `decision` | `allow`, `ask`, or `deny` |
| `name` | optional rule label used in messages and the dry run |
| `reason` | optional explanation printed with the decision |

Git tools are covered too: the mutating ones (`git_stage`, `git_commit`,
`git_reset`, `git_stash`, `git_tag`, `git_branch`, `git_remote`, `git_sync`,
`git_merge`, `git_rebase`, `git_worktree`, `git_pr`, `git_cherry_pick`,
`git_stack`) are matched against `exec` rules by the equivalent command, such
as `git push`, `git add -- <paths>`, or `git reset --hard <ref>`, and their
path arguments are checked against `write` rules; `git_status`, `git_diff`,
`git_log`, and `git_blame` use `read` rules. A `deny` on either the command or
a path blocks the call.

Rules are evaluated for every read, write, exec, and net tool call. Precedence is
`deny` over `ask` over `allow`; when no rule matches, the normal permission
defaults apply. Paths are normalized against the workspace root (so
`./src/../src/lib.rs` and `/abs/path/to/workspace/src/lib.rs` both match
`src/**`). Invalid rules are reported by `tipple config validate`.

For `exec`, an `allow` rule only covers a plain command: when the command
contains shell operators (`&&`, `||`, `;`, `|`, `&`, `(`, `)`, `>`/`<`,
backticks, or `$(…)`) the allow rule is skipped unless the pattern itself
names an operator. So `cargo test*` allows `cargo test --all` but not
`cargo test && rm -rf /`, and an explicit pattern such as `cargo test && *`
covers the chained form. Leading environment assignments are ignored when
matching, so `cargo test*` also covers `FOO=1 cargo test --all`, while
`FOO=1 rm -rf /` does not match a `cargo test*` allow rule and a `rm -rf *`
deny rule still catches it. `deny` rules still match the whole command string.

An `exec` allow rule also inspects path-like arguments in the command. If any path matches a `read` or `write` deny rule, the shell call is denied. Paths that expand outside the workspace through `$HOME`, `${HOME}`, or `~`, and paths with unresolved variable expansions, ask for approval instead of running under an exec allow rule.

Rules are evaluated for every read, write, exec, and net tool call. Git tools are
mapped to their equivalent command and paths: `git_sync` (`push`/`pull`/`fetch`),
`git_commit`, `git_merge`, `git_rebase`, `git_stash`, `git_tag`, `git_branch`,
`git_remote`, `git_worktree`, `git_reset`, and `git_stage` are checked against
`exec` rules with targets like `git push` or `git commit`, and the `paths` of
`git_stage` / `git_reset` are checked against `write` rules; read-only git
tools (`git_status`, `git_diff`, `git_log`, `git_blame`) map to `read` rules
against the workspace root. A matching `deny` rule always wins over a matching
`allow` rule; when no rule matches, the normal permission defaults apply.
Paths are normalized against the workspace root (so `./src/../src/lib.rs` and
`/abs/path/to/workspace/src/lib.rs` both match `src/**`). Invalid rules are
reported by `tipple config validate`.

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

## Shell allowlist mode

For a lighter-touch shell gate, turn on shell allowlist mode. Listed command
prefixes or glob patterns run without an ask; every other shell command asks,
while explicit deny rules (policy or `tools.rules`) and the Safeguard/safe-mode
blocks still win.

```toml
[policy]
shell_allowlist_mode = true
shell_allowlist = [
  "cargo test",
  "cargo build",
  "git status",
  "cargo *",
]
```

- Plain entries are token prefixes: `cargo test` allows `cargo test --workspace`
  but not `cargo testify`. Entries with glob characters (`*`, `?`, `[`) match
  the whole command string rebuilt from its tokens joined by single spaces.
- An entry is a token prefix, not a path scope: `cat logs` allows `cat logs
  extra` but not `cat logs/secrets/key`, and any argument with a `..` path
  component always asks, so `cat logs/../../etc/passwd` never matches a
  `cat logs` entry.
- Leading environment assignments are ignored for matching, so
  `RUST_LOG=debug cargo test` matches `cargo test`.
- Pipelines and operators (`|`, `||`, `&&`, `&`, `;`, newline) are split into
  segments and every segment must match an entry, so `cargo test & rm -rf x`
  asks.
- Subshells, command substitution (`$(...)` and backticks), variable expansion
  (`$PWD`, `${HOME}`) outside single quotes, unbalanced quotes, file
  redirections (`> file`, `>> file`, `< file`), and empty commands always ask. File-descriptor duplications such as `2>&1` stay part of the segment
  and do not change the decision.
- `sudo` is not stripped: `sudo cargo test` does not match a `cargo test` entry;
  allowlist `sudo apt-get update` explicitly when needed.
- Wrapper programs (`env`, `nice`, `nohup`, `timeout`, `stdbuf`, `time`, `command`,
  `exec`, `busybox`) are stripped before matching, so the wrapped command is what has to
  match: `env cargo test` is allowed by a `cargo test` entry, while `env rm -rf /`
  and `timeout 5 sh -c '...'` ask even when `env` or `timeout` is itself listed.
  `xargs` always asks because its arguments come from standard input.
- With the mode on, a shell command with no matching entry asks even when
  `tools.permissions.shell` is `allow`.

The dry run includes the allowlist decision and the matched entry:

```sh
tipple policy check exec "cargo test --workspace"
# decision: allow
# rule: shell allowlist `cargo test` (exec cargo test)
# reason: matched shell allowlist
# target: cargo test --workspace
# allow exec `cargo test --workspace`: matches shell allowlist entry `cargo test`
```

For an unlisted command the dry run reports `decision: ask` and names the
segment that did not match. Invalid or empty entries are reported by
`tipple config validate`.

## Org, project, and user layers

Policy as code can come from three places. They stack weakest to strongest:
**org < project < user**.

| Layer | File | Who writes it |
| --- | --- | --- |
| org | `<config_dir>/policy/org.toml`, pulled from the sync hub | an admin, through the hub |
| project | `.tippletree/policy.toml` in the repo (nearest ancestor wins) | the repository |
| user | `[policy]` in the user's `config.toml` | you |

Every layer uses the same document shape, a `[policy]` table holding the keys
the config already supports:

```toml
[policy]
preset = "strict"
shell_allowlist_mode = true
shell_allowlist = ["cargo test"]

[[policy.rules]]
name = "no-private-keys"
action = "write"
pattern = "**/*.pem"
decision = "deny"
```

Layer documents are validated as they are parsed, so a typo such as
`preset = "strcit"` fails with ``unknown policy preset `strcit`: expected
strict, balanced, or yolo`` instead of quietly falling back to the default
preset.

Layers merge by rule identity: a rule is identified by its `name`, or by
`action` and `pattern` when it has no name. A stronger layer replaces a weaker
layer's rule with the same identity, and rules that appear in only one layer
are simply added, so an org rule cannot be silently widened by a project rule
and a user rule can tighten or relax what the org set.

Scalar settings (`preset`, `shell_allowlist_mode`, `shell_allowlist`) follow the
same order: the strongest layer that sets them wins, and your own `config.toml`
wins over both when you actually set the value there (a non-default preset, an
enabled allowlist mode, or a non-empty `shell_allowlist`). A `[policy]` table
that leaves them at their defaults never overrides the org or project layer.
The list-valued `shell_allowlist` follows the same rule: a stronger layer
replaces the weaker list as a whole rather than appending to it, and a layer
that omits the setting leaves the weaker value in place.

When a project `.tippletree/policy.toml` sets `preset`, `tipple config set
policy.preset <value>` updates that project document instead of the user
config, since a default-valued user preset cannot override the project layer.
Within the merged set the evaluation order is unchanged: `deny` over `ask` over
`allow`.

Two commands show what the layers do. `tipple policy layers` lists every layer
that was found, where it came from, and the merged rule set with the layer each
rule came from; `tipple policy diff` is the dry run, printing only what the org
and project layers change against your own `[policy]` (a rule you already set
is reported as an override, not an addition):

```sh
tipple policy layers
# org: /home/me/.tippletree/config/policy/org.toml (1 rules)
# project: /work/app/.tippletree/policy.toml (1 rules)
# user: /home/me/.tippletree/config/config.toml (1 rules)
# preset: strict
# shell_allowlist_mode: false
# effective rules: 3
#   deny  write **/*.pem                  no-private-keys    [user]
#   deny  read  **/.env                   -                  [org]
#   deny  exec  curl *                    -                  [project]

tipple policy diff
# add read/**/.env: read deny [org, /home/me/.tippletree/config/policy/org.toml]
# add exec/curl *: exec deny [project, /work/app/.tippletree/policy.toml]
# preset: balanced -> strict
```

Both take `--cwd <dir>` (to pick a different project root for
`.tippletree/policy.toml`) and `--json`. Neither writes anything. A malformed
org or project document is reported as an error by these two commands instead
of being silently skipped, and `tipple policy check <action> <target>`
evaluates against the same merged rule set, as does the sandbox that gates
every tool call.

At runtime a layer that does not parse never blocks the session and never
silently loosens the policy:

- The org policy is remembered after every successful parse in
  `<state_dir>/policy/org.last-good.toml`. If the org file goes missing,
  becomes corrupt, or stops parsing, that last good copy keeps being enforced
  and a named warning goes to stderr (`org policy <path> is missing; keeping
  the last good org policy …`, or `… is not usable; keeping the last good org
  policy …`). Deleting the last good copy as well is what actually drops the
  org policy.
- A broken project layer (`.tippletree/policy.toml`) is reported as
  `warning: ignoring project policy <path>: <error>`; there is no cached copy
  because the file is in the repository and reviewed there.
- With no org policy at all (never fetched), there is nothing to warn about.

### Network allowlist

Policy rules also cover outbound network tools: `action = "net"` matches the
host of the URL an `http_request` or `web_fetch` call is about to reach, and
the decision applies per layer exactly like the path and command rules (org,
project, then user, with a later layer overriding an earlier rule of the same
action and pattern).

```toml
[[policy.rules]]
name = "github only"
action = "net"
pattern = "*.github.com"
decision = "allow"

[[policy.rules]]
action = "net"
pattern = "pastebin.com"
decision = "deny"
```

Hosts are matched lowercased, so `API.GitHub.com` matches `*.github.com`;
`*` matches every host, `*.example.com` matches any subdomain, and a plain
`example.com` matches only that host. A rule that allows a host also allows
its ports, because the port is not part of the matched target. Check a host
with `tipple policy check net api.github.com` or try a URL with
`tipple policy check net https://api.github.com/repos`.
