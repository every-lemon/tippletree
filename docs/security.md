# Security

TippleTree treats the model and every tool it can call as untrusted input. The
harness constrains what an adversarial model can do without relying on the
model behaving well.

## Threat model

- A model can emit arbitrary tool calls, malformed arguments, repeated loops,
  or tool output up to provider limits.
- A model can read files that contain prompt injection and follow it.
- A model can spawn subagents and try to gain permissions the parent does not
  have, or try to recurse through the `task` tool.
- A tool call can try to read or write outside the workspace, follow symlinks
  out of it, overwrite sensitive files, read provider keys from the
  environment, or kill the host process.
- MCP servers and the provider are trusted processes the user configures; the
  harness still validates their output and isolates failures.

## Rules

- **Permissions.** Every tool call resolves through `part/sandbox` against
  `[tools]` config: per-tool `allow` / `ask` / `deny`, glob rules in
  `[tools.rules.<tool>]` (most specific wins, `deny` always wins), then the
  default. `ask` returns `PermissionRequired` and the tool never runs. Session
  grants can allow a pattern but never override an explicit `deny`.
- **Filesystem confinement.** `read`, `write`, `edit`, `glob`, and `grep`
  resolve paths (including existing symlink ancestors) and reject anything
  outside the workspace unless explicitly listed with `allow_path`. Writes to
  `~/.ssh`, `~/.git-credentials`, `~/.netrc`, and the TippleTree config file
  are blocked.
- **Shell confinement.** The shell tool pins its working directory, clears the
  environment and re-adds only variables that do not look like secrets
  (`*_API_KEY`, `*_SECRET_KEY`, `*_ACCESS_KEY`, `*_TOKEN`, `*SECRET*`,
  `*PASSWORD*`, `*CREDENTIAL*`, `*PRIVATE_KEY*`). It runs in its own process
  group, kills the whole group on timeout, applies optional rlimits, and
  denies dangerous commands (`kill`, `pkill`, `killall`, `shutdown`, `reboot`,
  `halt`, `poweroff`, `mkfs`, `dd`, `init`) even if the user allowed shell.
- **Loop guards.** Tool output is truncated, tool calls have timeouts, the
  agent loop has a max-turn guard, cancellation is honoured between turns and
  inside tool execution, and malformed tool-argument JSON becomes a tool error
  instead of crashing the loop.
- **Subagents.** Children get a snapshot of the parent tool set without
  `task` (no recursion), inherit the parent sandbox, and run with `ask`
  degraded to `deny` (only explicit allows survive). `explore` and `plan`
  subagents are limited to `read`, `glob`, and `grep`. Children get their own
  session with `parent_id`, and parent cancellation cancels children.
- **MCP.** MCP tools are registered under `mcp__<server>__<tool>` with the
  normal permission rules (default `ask`). A dead or failing server reports an
  error, its tools are pruned, and the loop continues.
- **Compaction.** History is compacted to a summary when it approaches the
  context window; summarization failures keep the original history intact.

## Safe mode

Safe mode is the strict profile for untrusted repositories: network tools and
network shell commands are denied, package installs are blocked, and writes
stay inside the workspace (`allow_path` exceptions do not widen writes). It is
enabled by `--safe`, `[safe_mode] enabled = true`, `TIPPLE_SAFE_MODE=1`, or a
`.tippletree/safe-mode` marker file in the repository. Subagents inherit it.
See [safe-mode.md](safe-mode.md).

## Blocked

- Path traversal (`..`, absolute paths) and symlink escapes for file tools.
- Writes to SSH keys, git credentials, `.netrc`, and the config file.
- Provider API keys, tokens, and secret-looking environment variables inside
  shell commands.
- Parent/system process kill and power/disk commands in shell.
- Recursive `task` calls and privilege escalation inside subagents.
- Unbounded loops, runaway shell commands, and unbounded tool output.
- Permission escalation through malformed arguments or injected file content:
  injected text is returned as data, and any action it suggests still goes
  through the same permission checks.

## Known limits

- The shell tool is policy-configured, not kernel-jailed: once a shell command
  is allowed it runs as the user and can read files the user can read. Use
  `deny` rules, tight allow patterns, or run TippleTree under an OS sandbox
  (Landlock/seccomp/container) for stronger isolation.
- The dangerous-command blocklist is a heuristic; obfuscated commands (encoded
  payloads, unusual interpreters) can evade it. It is a backstop, not a
  boundary.
- Prompt injection cannot be detected or sanitized; the guarantees come from
  permissions and confinement, not from trusting content.
- MCP servers are user-configured executables and run with the user's
  privileges.
- `shell` env scrubbing covers environment variables only; secrets stored in
  files readable by the user are only protected by file-tool path rules.
