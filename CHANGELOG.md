# Changelog

## 0.0.1

First release of TippleTree, a terminal coding agent.

`apply_patch` and `patch` now create a missing parent directory for a new file
and, when it cannot be created, name it in the error
(`cannot create <dir>: parent path is a file` for a file in the way, or the OS
error), instead of surfacing a bare `File exists` or the file label alone.

The shell allowlist section of `docs/policy.md` now names `&` and `&&` among
the segment separators and says what the glob match compares against, and a
`documented_allowlist_guarantees_hold` test pins every documented guarantee.

Shell allowlist mode now asks for commands that use variable expansion
(`$NAME`, `${NAME}`) outside single quotes, since the expanded text is not what
the entries matched, and it looks through `busybox` applet prefixes.
The TUI notification hook (`notify_command` / `TIPPLETREE_NOTIFY_COMMAND`) now
runs on a waiter thread, so every notification no longer leaves an unreaped
child behind for the rest of the session; the hook still gets the message only
through `TIPPLETREE_NOTIFY_BODY`.

`tipple bug bundle` now scrubs the log tail it packs: configured provider keys,
sensitive environment values, and `Bearer` tokens in `log.txt` are replaced by
`[REDACTED]`, matching what the bundle's own README promises.

- Partial text from a provider stream that fails mid-way is no longer left on
  screen next to the retried answer: the agent emits `StreamReset` carrying
  the text already committed by earlier auto-continued requests of the same
  turn before retrying or falling back, the TUI and web UI replace the
  streaming bubble with that text, the `tipple serve` protocol adds a
  `message/reset` notification, and the replay transcript drops the abandoned
  text.
- `tipple serve --web` only answers loopback `Host` headers when it is bound to a loopback address: a request whose `Host` names another host, or whose `Origin` is not the same loopback origin, is refused with `403`, so a page from another site cannot drive the local API through the browser.
Subagents now inherit the safeguard mode from config when the parent loop uses default safeguard settings, and they keep the parent audit path, so a strict policy preset no longer falls back to standard safeguard mode inside `task` or `parallel_tasks`.
`tipple notify` now reports a failing `TIPPLETREE_NOTIFY_COMMAND`: the hook's
non-zero exit (or signal death) is printed to stderr and the command exits 1
instead of succeeding silently, and the title and body are handed to the hook
only through `TIPPLETREE_NOTIFY_TITLE`/`TIPPLETREE_NOTIFY_BODY` so a message
containing shell metacharacters is delivered verbatim.

Web policy now canonicalizes the host with the WHATWG IPv4 rules, so integer,
hex, octal and short host forms such as `http://2130706433/` or
`http://127.1/` are recognised as the loopback or private address they resolve
to and rejected by the private-host guard and by host deny entries.
- A malformed org or project policy layer is skipped with a `warning: ignoring org policy <path>: <error>` on stderr at runtime instead of failing the session, while the rest of the merged policy still applies; `tipple policy layers` and `tipple policy diff` still report the parse error.
- File write tools open the checked path with `O_NOFOLLOW` on Unix
  (`tipple_sandbox::write_file_no_follow`), so a symlink swapped in after the
  path check makes the write fail instead of landing outside the workspace.

Shell allowlist mode now looks through wrapper programs (`env`, `nice`,
`nohup`, `timeout`, `stdbuf`, `time`, `command`, `exec`) and requires the wrapped
command to match an entry, so listing `env` or `timeout` no longer allows any
command they wrap; `xargs` always asks.
- Subagents now inherit the safeguard mode from config when the parent loop uses default safeguard settings, and they keep the parent audit path, so a strict policy preset no longer falls back to standard safeguard mode inside `task` or `parallel_tasks`.
- Local mock HTTP server: `tipple mock serve [routes] [--host <addr>] [--port <n>] [--quiet]` answers requests from a `.tippletree/mock-routes.toml` table (method, path, status, headers, body, description; `*` method wildcard, query ignored) and returns a 404 body naming the known routes when nothing matches, while `tipple mock check [routes] [--json]` validates the table without binding a socket.
- A model-supplied `command` override passed to `lint`, `coverage`,
  `dependency_audit`, `test_run` or `fix_build` is now evaluated like a shell
  command: `[policy]` `exec` rules and safe mode's network and install denial
  apply to it, so those tools can no longer run an arbitrary command past the
  approval gate.

- `tipple dashboard` and its HTML report now list only sessions whose working
  directory is inside one of the reported workspaces, so a single-repository
  dashboard no longer pulls in the newest sessions from unrelated repositories
  on the machine.
- Dashboard HTML escapes everything it renders from a report: a dependency
  lockfile path or a coverage tool name containing `<`, `>` or `&` is written
  as escaped text instead of markup, so a repository path can no longer inject
  HTML into `tipple dashboard serve` or `tipple health --html`.
The tool-call audit log is now hash-chained: each entry carries the previous
entry's hash and its own SHA-256 over the entry fields, so a rewritten or
deleted line is detected. `tipple audit-log` reports the first broken line and
marks the chain broken in its `--json` output; `--verify` checks the chain and
exits non-zero when it is broken, and `--export <path>` writes the chained log
as JSONL (`-` for stdout). Entries written before the chain existed are read as
legacy records.

A model-supplied `command` override passed to `lint`, `coverage`,
`dependency_audit`, `test_run` or `fix_build` is now evaluated like a shell
command: `[policy]` `exec` rules and safe mode's network and install denial
apply to it, so those tools can no longer run an arbitrary command past the
approval gate.
- `tipple dashboard serve` gained an editor action: `POST /api/actions/report`
  renders the dashboard HTML and writes it to `dashboard-report.html` in the
  workspace folder (or the served directory), answering the written path and
  byte count; viewers get 403 `requires editor` and the page only shows the
  Export button when `/api/whoami` reports `can_act`.
- Knowledge store writes are locked and atomic: `KnowledgeStore::add`,
  `remove`, and `ingest_docs` take a per-file lock and replace `knowledge.json`
  through a temp-file rename, so concurrent writers no longer drop entries and
  a reader never sees a half-written file.
- Memory writes keep hand-written content: lines in `memory.md` that are not
  `- ` bullets (headings, notes) are preserved on the next add or remove
  instead of being dropped by the rewrite.
- Patch policy rules no longer skip an `ask` decision when a patch touches one allowed path and one path with an `ask` rule; the tool now requires confirmation as expected.
- `tipple dashboard serve` now follows the workspace role model: when the
  configured workspace has a `members.toml`, the caller's role is resolved
  per request (`/api/whoami` reports user, role and whether they can act),
  viewers can read every dashboard view, and write (non-GET) requests are
  refused with 403 `requires editor` for viewers while editors and owners
  pass; non-members are refused with 403 and workspaces without
  `members.toml` keep the owner-level local behaviour.
- Local mock HTTP server: `tipple mock serve [routes] [--host <addr>] [--port <n>] [--quiet]` answers requests from a `.tippletree/mock-routes.toml` table (method, path, status, headers, body, description; `*` method wildcard, query ignored) and returns a 404 body naming the known routes when nothing matches, while `tipple mock check [routes] [--json]` validates the table without binding a socket. It runs the same mock engine as `tipple http mock`; `[[route]]` and `[[routes]]` tables both work.
- `tipple audit-log` reads the log as bytes line by line: a malformed or non-UTF-8 line is skipped on its own instead of making the whole audit log look empty.
- Policy layers command and runtime wiring: `tipple policy layers` shows the org, project, and user layers with the merged rule set (each rule tagged by the layer it came from), `tipple policy diff` dry-runs what the org and project layers change, and `tipple policy check` plus the sandbox rule set now evaluate the merged policy, so an org policy pulled from the hub actually governs tool calls.
- Policy presets no longer overwrite an explicit `[tools] default`: a
  `strict` preset leaves a user-set `allow` or `deny` default intact, and a
  `yolo` preset only raises the untouched default to `allow`, matching the
  documented "explicit settings win" precedence.
- Org policy records sync through the hub: `<config_dir>/policy/org.toml` is uploaded and downloaded as the `policy/org.toml` record, so an admin can publish the org policy with `tipple sync upload` and every client picks it up with `tipple sync download`.
- The `http_request` tool refuses cross-host redirects when `auth` is set: a
  redirect from the requested host to another host now fails with the target
  host named instead of forwarding the bearer token, basic credential, or auth
  header; anonymous requests still follow up to five hops.

- Layered policy scalars follow the documented order: the user's `[policy]` `preset`, `shell_allowlist_mode` and `shell_allowlist` now win over the org and project layers when set, and a default-valued `[policy]` no longer clobbers the layer values.
- Layered policy documents: an org policy file, a project `.tippletree/policy.toml`, and the user's `[policy]` now merge as one policy set with org < project < user precedence, where a stronger layer overrides a rule with the same name (or action and pattern) and scalar settings take the strongest layer that sets them.
- Memory store writes are serialized and atomic: `MemoryStore::add`,
  `add_many`, and `remove` take a per-file lock (stale locks older than 30s
  are reclaimed) and replace the file through a temp-file rename, so
  concurrent `memory` tool writes no longer drop each other's entries and a
  reader never sees a half-written `memory.md`.
- Sync downloads write atomically: downloaded records, conflict copies, and the sync state file go to a temp file in the same directory and are renamed into place, so an interrupted download cannot leave a truncated settings, session, or state file.
- Faster prompt-injection scanning: `normalize` and `has_hidden_characters`
  take an ASCII fast path, so `tipple perf run` measures `injection_scan` at
  248 us/iter instead of 284 us/iter (-12.7%) with identical findings.
- Updater version comparison follows semver prerelease precedence: numeric
  identifiers compare numerically (`rc.10` > `rc.2`), numeric identifiers rank
  below alphanumeric ones, and shorter lists rank lower when prefixes match;
  `Version::parse` rejects empty prerelease identifiers.

- Worklog reads now skip a malformed or torn line in `entries.jsonl` instead
  of failing the whole read, matching the usage ledger and session store; the
  active timer still reports a corrupt state.
- `[[lsp.server]]` config entries are now honoured: the documented alias maps
  to `lsp.servers` instead of being silently ignored, and examples/config.toml
  covers every current config section (review_bots, routing, lsp, marketplace,
  workspace, multi_repo, sync_server) with a test that keeps it complete.
- Sync hub token check is constant time: the hub compares the bearer token without a short-circuiting string compare, so a wrong token cannot be guessed byte by byte.
- Policy rules for git tools: git tools now map to policy actions, with
  `git_sync`/`git_commit`/`git_merge`/`git_rebase`/`git_stash`/`git_tag`/
  `git_branch`/`git_remote`/`git_worktree`/`git_reset`/`git_stage` checked as
  their equivalent commands, `git_stage` and `git_reset` paths checked against
  write rules, and read-only git tools mapped to read rules.
- Settings sync redacts the hub token: the synced copy of `config.toml` writes `[sync_server] token` as `<redacted>` alongside the provider keys and MCP values, and a pull never overwrites the local hub token with the placeholder.
- Safe mode end-to-end coverage: a CLI test runs the demo provider in safe mode against a temp repo, asserting network commands, package installs, and out-of-workspace writes are denied while in-workspace write/edit/read succeed; sandbox denials now surface the specific safe-mode reason instead of a generic failure.
- LSP refactor tools: the `lsp` tool gains `references` (normalized locations), `rename` (workspace edit application with workspace-scope and sandbox write checks, optional `new_name`/`apply`), and `code_action` (list actions at the cursor and apply one by title or index, resolving `codeAction/resolve` when the server defers the edit); documented in docs/lsp.md.
- Exec allow rules now respect path rules: shell commands whose path arguments match a read or write deny rule are denied, and paths outside the workspace (`$HOME`, `${HOME}`, `~`) or with unresolved variable expansions ask instead of running under an allow rule.
- Release pre-flight checks: `tipple release` planning now rejects an empty
  commit range, an existing target tag, and a requested version that is not
  greater than the current one, before `--apply` writes the manifest,
  changelog, or a release commit.
- HTTP client tool: `http_request` builds an API call (method, URL, query,
  headers, JSON/form/text body, timeout, redirect control) with auth resolved
  from `env:NAME` or `[secrets] refs` references (bearer, basic, custom header),
  returning status, headers, and a size-capped body with resolved secrets and
  sensitive headers redacted to `***`; documented in docs/http-client.md.
- Saved HTTP requests: `.tippletree/http-requests/*.toml` (and the user-level
  `~/.config/tippletree/http-requests/`) hold named requests with `{{param}}`
  placeholders and default values; `http_request` runs one by name through
  `request` plus `params`, and `tipple http list|show|run` lists, shows, and
  sends them with `--param name=value` overrides, showing sensitive header
  values as `***` in `show` output.
- Local HTTP mock server: `tipple http mock routes.toml [--port N]` serves
  canned responses from `[[route]]` entries (method, path glob, status,
  headers, body) on `127.0.0.1`, returning `404` for unmatched requests, with
  the same server available as `tipple_tools::http_mock::MockServer` for tests
  that record each request they receive.
- `tipple http run` guards private targets: loopback, private, and link-local
  addresses (including the `169.254.169.254` metadata address) are refused with
  a message naming the host, and `--allow-private` opts back in for local mock
  runs.
- Zero HTTP timeouts are rejected: `timeout_secs = 0` now fails with
  `timeout_secs must be at least 1 second` instead of being clamped to a
  one-second timeout.
- Saved HTTP requests keep run-time overrides: when `http_request` runs a
  saved request by name, headers, query parameters, timeout, redirect and body
  fields supplied in the call now override the saved values instead of being
  ignored, and a run-time header replaces a saved header with the same name in
  any casing.
- Non-UTF-8 HTTP response bodies are summarised: a binary body is returned as
  `[binary body: N bytes; not valid UTF-8]` instead of being decoded into
  replacement characters in the transcript, while a UTF-8 body truncated in the
  middle of a character keeps its valid prefix.
- Sensitive request header values are redacted: a credential sent as
  `Authorization`, `Cookie`, `Proxy-Authorization`, `X-API-Key`, or `API-Key`
  in `headers` is now replaced with `***` in the response headers, body, and
  final URL, the same way resolved `auth` secrets already were.
- HTTP header validation: header names with characters outside the HTTP token
  set and header values carrying control characters, newlines, or non-ASCII
  text are now rejected up front with the offending header named, instead of
  failing inside the HTTP client at send time.
- HTTP auth headers replace case-variant duplicates: when a request sets both a
  header in `headers` and `auth` for the same name with different casing (for
  example `authorization` plus bearer auth, or `x-api-key` plus header auth),
  the auth value replaces the header instead of sending two of them.
- Saved HTTP requests are found from subdirectories: the project directory
  `.tippletree/http-requests/` is now located by walking up from the working
  directory, so `tipple http list|show|run` and the `http_request` tool see
  requests defined at the repository root from anywhere in the tree.
- HTTP redirect guard now compares origins, not just host names: a credentialed
  request refuses redirects to another port or scheme on the same host
  (default ports normalised, so `https://example.test:443` and
  `https://example.test` match), and credentials sent as `Authorization`,
  `Cookie`, `Proxy-Authorization`, `X-API-Key`, or `API-Key` headers are guarded
  the same way `auth` already was.
- Mock route validation: `tipple http mock` and `MockRouteTable::parse` now
  reject an empty route path, a path without a leading `/`, a path containing a
  query string, or an invalid glob pattern instead of accepting a route that can
  never match a request.

- Interrupted-update recovery at startup: if `tipple` starts with a `<binary>.backup` still beside it from an update that never finished, it runs its own `--version` check — a healthy binary drops the leftover backup with a note (`interrupted update cleaned up`), and a binary that fails the check has the previous binary restored over it with a message to rerun the command. The check is skipped when there is no backup and inside the spawned version probe.
- Update rollback after a killed or panicking updater: `tipple update` now restores the installed backup it left beside the binary when the `--apply-update` child exits non-zero (including a signal or a panic, where the child never reaches its own restore step) and says `previous binary restored`; the restore is a no-op when the child already put the old binary back or never replaced it.
- `tipple doctor` probes the sessions and log directories: both are write-tested like the state directory and an unwritable one is reported `[fail]` with its path, failing the health check instead of only listing the log directory as information.
- Log scrubbing covers sensitive environment values too: the file logger now uses the same wider secret list as crash reports (values of KEY/TOKEN/SECRET/PASSWORD/PASSWD/CREDENTIAL/AUTH-named environment variables, at least 8 characters) so a bare secret in a log line is redacted before it reaches disk.
- Crash report secret scrubbing covers sensitive environment values: values of environment variables whose name contains KEY, TOKEN, SECRET, PASSWORD, PASSWD, CREDENTIAL or AUTH (at least 8 characters) are redacted wherever they appear in a report or the panic note, not only when prefixed by `NAME=`.
- Panic hook can no longer abort the process: the hook body runs inside `catch_unwind` and falls back to the previous (default) hook when the crash report cannot be written or anything in the hook fails, and it writes its note with a failure-tolerant `writeln!` so a closed stderr cannot turn a panic into a double-panic abort.
- Crash report log tail is read bounded: the panic hook seeks to the last 8 KB of the log file instead of reading the whole file into memory, so a large log (for example a `[general] log_file` pointing at a multi-gigabyte file) can no longer stall or exhaust memory while a crash report is being written.
- Crash report retention: writing a new panic report prunes older `crash-*.log` files so only the newest 20 are kept; `tipple crash-report --list` shows the newest first.
- `tipple crash-report`: prints the last panic report written under `<state dir>/logs/crash-*.log`, with `--path` for just the file path, `--list [--limit N]` for recent reports newest first, and `--json` for the report with its path and size; it exits 1 with `no crash report found` when there is none.
- Crash reports carry a redacted backtrace: the panic hook captures a backtrace into the `crash-<timestamp>.log` report, and the report is scrubbed before writing — known provider keys and `Bearer` tokens, `ghp_`/`sk-`/`AKIA`/`xoxb-`-shaped tokens, `NAME=value` environment assignments (value replaced with `[REDACTED]`), and absolute paths outside the current workspace (replaced with `[path]`), including the message printed on stderr.
- Background job restart recovery: a job record keeps the wrapper's process start time (`/proc/<pid>/stat` on Linux), so after a restart a recycled pid is no longer mistaken for the job — `tipple jobs list` and `get` reconcile it to `lost` instead of reporting it `running` forever; records without the field keep the old pid-only check.
- Usage ledger appends are crash-safe: `UsageLedger::record` starts the file on a fresh line when a crash left a partial trailing record, so the new usage entry parses instead of being glued to the broken line and dropped, and malformed or partial lines are still skipped when reading.
- Interrupted-turn repair covers the whole history: `repair_interrupted` fills in an error tool result for every unanswered tool call in the transcript, not only the calls of the last assistant message, so a session crashed twice (or resumed after an earlier interrupted tool call with no result) no longer hands the provider a transcript with unpaired tool calls; partially answered tool turns keep their existing results and gain placeholders for the missing ones.
- Session rewrites are atomic: `truncate_messages`, `truncate_user_messages`, and `rewind_to_turn` write the new transcript to `<session>.jsonl.tmp`, sync it, and rename it over the session file, so a crash or a failed write mid-rewrite leaves the previous session intact and resumable instead of a half-written file; the partial tail of a crashed append is still skipped on load.
- Shell allowlist mode for policy rules: `[policy] shell_allowlist_mode = true` with `shell_allowlist` command prefixes or glob patterns lets listed shell commands run without asking while everything else asks, with explicit denies still winning, conservative handling of env assignments, pipelines, subshells, and sudo, and dry-run explanations naming the matched entry.
- SQL tool `indexes` action: lists each index with its table, name,
  uniqueness, and indexed columns for SQLite (`PRAGMA index_list`/`index_info`,
  skipping internal `sqlite_autoindex_*` entries), PostgreSQL (`pg_indexes`),
  and MySQL (`information_schema.statistics`).
- Database clients: `tipple db list|introspect|query|migrate` for SQLite and
  PostgreSQL with named `[databases.<name>]` connections (`url`, `read_only`);
  introspection covers tables, columns, and indexes, queries run read-only by
  default with row limits and table/json/csv output, and `migrate --schema`
  drafts `CREATE TABLE`/`CREATE INDEX`/`ALTER TABLE ADD COLUMN` statements as a
  dry run with `--apply`; credentials in connection URLs are redacted from
  every output and error and PostgreSQL passwords are passed through
  `PGPASSWORD`; documented in docs/data.md and docs/configuration.md.

- Ready-made examples under `examples/`: a sample `TIPPLE.md`, `.tippletree/`
  environment recipes, agents, commands, a skill, a prompt snippet, a review
  checklist in `.tipple/review.md`, shell-hook and hook-script snippets, a
  custom theme, and a fully commented `config.toml` listing every section and
  key with its default; documented in docs/examples.md, linked from README and
  the related docs pages, and `tipple init` prints where to find them.

### CLI
- README command table now lists `tipple crash-report` and `tipple mock`, and a test checks every top-level command is named in the README.
- `tipple sessions compact --write` drops bookmarks whose message index falls past the compacted transcript, so a compacted session no longer reports bookmarks pointing at messages the snapshot removed.
- `tipple remote run|sync|copy --json` failures now emit a single JSON error object (`{"error": "..."}`) on stdout with exit 1 instead of a human stderr line, matching the successful JSON response shape.
- `tipple sessions import` with `--format auto` (the default) recognizes a native Tipple export and restores its cwd, model, title, usage, and cost; previously such a file was read as an OpenAI message list, which rooted the imported session at the current directory and dropped the rest.
- `tipple sessions export` and `tipple sessions import` with an unknown `--format` now return a usage error (exit 2) instead of exit 1, matching the CLI exit-code convention for an invalid option value.
- `tipple remote run --target <unknown>` now reports a usage error (exit 2) naming the expected targets instead of treating the invalid option value as a handled failure (exit 1).
- `tipple container run` with an empty command now exits `2` (bad usage) like `tipple remote run` and the CLI exit-code convention in docs/commands.md, instead of `1`.
- Container sandbox command timeouts kill the whole process group: docker build/run/exec commands are isolated in their own process group and a timed-out command kills that group, so child processes spawned by a timed-out container command no longer survive the timeout.
- `tipple sessions compact <id> [--write] [--json]` rewrites a session file losslessly: messages superseded by the latest compaction snapshot are replaced by that snapshot, earlier compaction events and stale usage lines are dropped, and the session reloads with the same messages, usage, and cost.
- Session files migrate on open: loading a session written before the schema `version` field (or at an older version) rewrites its header to the current version atomically, keeping every message and event line; if the file cannot be rewritten the session still loads.
- Persistent shell `cwd` overrides fail cleanly: a `cwd` that does not exist now exits with status 2 and skips the command instead of warning and running it in the previous directory, and the session stays usable afterward.
- Session file schema version: the session header line now records a `version` (current 2), and files written before the field existed load as version 1, exposed as `SessionState.schema_version`; documented in docs/configuration.md.
- `grep` with an explicit file `path` now reports the file relative to the working directory and applies the `glob` filter to it, so `path: "src/main.rs", glob: "*.rs"` matches as expected instead of comparing the filter against an absolute path.
- Anthropic export keeps thinking signatures: `tipple sessions export --format anthropic` now writes the `signature` of each thinking block, so re-importing the export restores the block the Anthropic API expects instead of a signature-less copy.
- `grep` and `glob` honor the workspace `.gitignore`: ignored files and directories are skipped, with `!` negation rules re-including earlier matches, so search tools no longer return build output and generated directories outside the fixed skip list.
- SSH remote runs keep the remote error message and exit code when the connection fails before reading the command from stdin: a broken stdin pipe no longer turns `Permission denied (publickey).` or an unreachable-host error into `Broken pipe`.
- MCP stdio servers run with a scrubbed environment: the host environment is filtered through the same blocked-variable rules as the shell and hook spawners, and explicit `[mcp.<name>.env]` entries are still applied on top.
- Shell allowlist rejects file redirections: a segment carrying `>`, `>>`, or `<` now asks instead of matching an allowlisted prefix, while descriptor duplications such as `2>&1` keep matching.
- Policy rules resolve symlinks before matching: `[policy]` write/read rules now also test the canonical path of a target, so a symlink inside the workspace that points into a denied directory (`secrets/**`) no longer bypasses the rule.
- `http_request` redirects re-check the web host policy on every hop instead of following internal targets after a public redirect, and stop after five hops with a clear error.
- Container sandbox commands scrub the environment: `docker info`, `docker run`/`exec`/`rm`/`build`, and container cleanup spawn with the same blocked-variable filter as the `shell` and `remote` tools, so provider keys and tokens are not inherited by the docker CLI.
- Policy docs: docs/policy.md now lists the git tools under the read, write, and exec actions and describes how their equivalent commands and path arguments are matched.
- SSH remote profiles and file copy: `[remote.ssh_profiles.<name>]` hosts selected by `remote.ssh_profile`, `tipple remote copy [--from] <source> <destination>` over `scp -r` with the active profile, and default `BatchMode=yes` plus `StrictHostKeyChecking=accept-new` connection options unless the user supplies their own.
- Container sandbox per task: `.tippletree/environment.toml` defines a per-repository container (image, Dockerfile build, existing container, or docker compose service) with a workspace bind mount, env, mounts, network, and timeout; the `shell` tool runs commands in a task container started on first use and removed on drop, and `tipple container status|run [--cwd <dir>] [--timeout-ms <n>] [--json]` inspects the environment and runs one command inside it with a clean error when Docker or its daemon is unavailable.
- Remote targets scrub the environment: `tipple remote` runners (`local`, `docker`, `devcontainer`, `ssh`) and `rsync` sync spawn their child processes with the same blocked-variable filter as the `shell` tool, so provider keys and tokens are not inherited.
- Browser DevTools connect timeouts: the websocket client bounds the TCP connect and the HTTP upgrade handshake at five seconds each, so an endpoint that accepts the socket and never replies fails with `browser connection failed: timed out` or `browser handshake timed out` instead of hanging the browser tool.
- Golden eval suite: `tipple eval run golden --demo` adds deterministic offline tasks for compaction preview, session replay export, the review-first `patch` tool, persistent `kernel` sessions, the failure ladder, review-bot fan-out through a local mock provider, and `tipple impact` test selection.
- Windows update self-replace: when the installed `tipple.exe` cannot be overwritten in place, the updater moves the running binary to `tipple.old`, installs the staged binary, restores the previous binary if the install fails, and clears a leftover `tipple.old` from an earlier update both before the swap and after a healthy verification.
- Windows release asset staging: `tipple update` recognizes the `tipple-windows-x86_64.zip` asset, extracts `tipple.exe` from the zip instead of staging the archive bytes as the binary, and still reads the `tipple` entry from `.tar.gz`/`.tgz` archives.
- Policy rules cover the `ast_edit` tool (write rules for edits, read rules for previews unless `write` is false), and `notebook` reads map to read rules while execute and write-back map to write rules.
 origin/main
- Tool-call audit log redaction: recorded arguments are scrubbed before they are written, replacing sensitive fields (tokens, secrets, passwords, credentials, authorization headers), `NAME=value` lines with those names, `Bearer` tokens, `ghp_`/`sk-`/`AKIA`-style prefixes, and secret query parameters with `[redacted]`; `tipple audit-log` prints the redacted text.
- Profiling and performance baselines: `tipple perf run` times a fixed set of hot-path workloads (commit-subject analysis, injection scan, line diff, output truncation, test-path classification) as ns/iter, `--save-baseline <label>` stores one under `<state dir>/perf/`, and `--baseline <label> --threshold <pct>` compares against it and exits 1 naming every workload that regressed past the threshold (default 10 percent); `tipple perf sample [-- <command>]` names the hottest functions from `perf record`/`perf report` when the kernel allows it and falls back to a timing-wrapper ranking with the reason printed; `tipple perf list` shows stored baselines; documented in docs/perf.md.
- Soak audit: `scripts/soak.py --binary target/debug/tipple` drives a 300-turn scripted `tipple run` session against a stub Anthropic provider (100 KB tool results, repeated compactions) and fails on RSS above 128 MB, more than 64 file descriptors or 32 threads, temp-file leftovers, a stalled process, or missing turns/compactions; wired into the scheduled `.github/workflows/soak.yml` workflow.
- Tool output spool is bounded: large tool outputs saved under the state directory are evicted oldest-first beyond 200 files or 50 MB, keeping the newest output.
- Offline eval smoke suite: `tipple eval run demo --demo` uses a built-in `demo` suite matched to the scripted demo provider, writes and reads `tipple-demo.md`, and the `core` suite is documented as needing a real provider.
- Context compaction v2: budget-aware compaction enforces `threshold × context window`, trims kept recent turns until the compacted transcript fits, carries pinned task/open-file/decision facts plus per-file memory snippets verbatim into the summary, and adds `/compact preview` in the TUI and chat to show kept, summarized, dropped, and pinned content before it runs.
- Plugin marketplace index: `[marketplace] index` (local path, `file://`, or `https://`) plus `tipple plugins search [query] [--index <src>] [--json]` reads a JSON index of plugins, skills, and themes (name, version, kind, description, author, source, sha256, tags), validates it (version, duplicate names, sha256 shape, kind), and searches names, descriptions, authors, and tags; unreachable or malformed indexes fail with the source named and nothing is written. `tipple plugins install <name> [--index <src>] [--force] [--json]` installs an index entry: it fetches the `.tar.gz`/`.tgz` archive (or reads a local directory source), verifies the bytes against the entry's sha256 before anything is written, unpacks into a staging directory rejecting absolute or `..` paths, requires `.tipple-plugin.toml` at the root or in a single top-level directory whose name and version match the index, and records the install in `installed.json`. `tipple plugins update [name] [--index <src>] [--json]` reinstalls each installed plugin whose marketplace entry has a newer version, comparing versions by numeric segments, and reports updated, up to date, ahead of index, not in index, or a failure reason without touching the installed files on a failed update. `tipple plugins validate <dir> [--json]` checks a plugin directory before publishing (manifest, skills directory, hook scripts, WASM modules, and warnings for an empty description or an empty plugin), and `tipple plugins pack <dir> [--output <file>] [--json]` writes a reproducible `.tar.gz` whose entries sit under `<name>-<version>/`, prints its sha256, and emits a ready-to-paste index entry.

- Background job completion notifications: `tipple jobs watch [--once] [--notify] [--interval-ms N]` waits for running jobs and prints one line per completion (exit 1 when a job failed) while `--notify` sends OSC 777, a bell, and `TIPPLETREE_NOTIFY_COMMAND` for each finished job; the TUI sends the same job-completion notice once per job when the window is unfocused, and jobs stay reconciled from disk across restarts (finished jobs keep their exit code, dead pids without an exit file become `lost`, log tails stay readable).
- Background job registry hardening: `tipple jobs list` and `tipple jobs watch` now skip a corrupt `<id>.json` job record instead of failing the whole listing, and `part/jobs` gained tests for wait timeouts, running-only listings, missing logs, clearing finished jobs, kill on a finished job, and tail offsets past the end of a log.
- Test selection and coverage loop: `tipple test affected` maps changed files to the test targets that cover them (cargo packages and matching integration test targets for Rust, module-named test files for JS/TS, Python, and Go, manifests and changed test files themselves) and runs only those, falling back to the full suite when a changed code file has no matching target; `tipple test loop` runs a coverage-guided loop that reports uncovered line ranges in the files just edited, asks the `testgen` agent to close them, and stops on target reached, failing tests, no coverage progress, or the iteration limit.
- Dependency upgrades: `tipple upgrades` proposes cargo/npm/pip/go upgrades
  grouped into safe and risky, with per-proposal changelog links and summaries
  plus advisory summaries matched from the dependency audit, and `--apply`
  updates each chosen package (`cargo update -p --precise`, `npm install`,
  `pip install`, `go get`) before running the ecosystem test suite;
  `--json`, `--all` for risky upgrades, `--package` filters, and `--timeout`;
  documented in docs/upgrades.md.
- Local web dashboard server: `tipple dashboard serve` binds `127.0.0.1`
  (`--port`, default 8788) and serves a read-only, self-contained HTML/JS
  dashboard with sessions, cost analytics, repo health, active tasks, and
  recent activity; access is tokenised (`--token` or a per-run token, delivered
  by the printed URL, `Authorization: Bearer`, `X-Dashboard-Token`, or an
  HttpOnly `SameSite=Strict` cookie) with loopback Host and Origin checks, and
  JSON routes `/api/dashboard`, `/api/stats`, `/api/health`, `/api/sessions`,
  `/api/tasks`, `/api/activity`, and `/healthz`; documented in docs/health.md.

- Multi-agent review bots: `tipple review --bots` runs the built-in `correctness`, `security`, `tests`, `performance`, and `docs` reviewer bots (or bots from `[review_bots]` with `name`, `focus`, `prompt`, `provider`, `model`, and `timeout_secs`) concurrently over the working-tree diff, merges findings that share a file, line, and reason while keeping the highest severity and every contributing bot, ranks them by severity and file:line, prints a text or `--json` report, and posts the merged findings as inline PR comments with `--pr <number>`.
- Project memory through the sync hub: `.tippletree/memory.md` at the repository root uploads and downloads as the record `projects/<project>/memory.md` (repository directory name in kebab-case), with the same last-synced hash and conflict-copy handling as other hub records.
- Hub-backed `tipple sync`: with `[sync_server]` set and no `[sync] remote`, `tipple sync` (download then upload), `pull`, `push`, and `status` use the sync hub instead of a git remote, with `status` listing pending uploads and downloads; a configured git remote still wins.
- Semver and breaking-change analyzer: `tipple semver [--base <ref>] [--head <ref>] [--json]` compares the public items (`pub fn/struct/enum/trait/const/static/type/mod`) of every workspace crate between two refs using `git show`, classifies removed or signature-changed items as breaking and new items as additive, counts changed files that touch no public item as internal, suggests the next version (breaking is major on 1.x and minor on 0.x; additive is minor on 1.x and patch on 0.x), and prints a changelog-ready summary grouped into Breaking and Added.
- Model routing policies: `[routing]` tiers select `model`, `provider`, `reasoning_effort`, and fallback chains by role (`[routing.role_tiers]`), per-tool override (`[routing.tool_tiers]`), role `tier`, or `routing.default_tier`; tier requirements (`max_input_cost_per_million`, `max_output_cost_per_million`, `min_context_window`, `require_tools`, `require_images`) skip unsupported routes with recorded reasons; `tipple models routes` / `tipple models --routes` prints the resolved chains and why each route was chosen.
- Multi-repo orchestration: `tipple multi "<prompt>" [--repo <path>]... [--no-pr] [--json]` runs `tipple run` in every repository (from `[multi_repo] repos` or `--repo`), opens a pull request in each with `tipple pr`, and rewrites each body with a `### Linked pull requests` list naming the others through `gh pr edit`; `[multi_repo]` config holds `repos` and `base`.
- Sync hub: `tipple sync serve --port 8787 --token <token> [--storage <dir>]` serves a per-workspace record store over HTTP (`GET /v1/health`, `GET /v1/records?workspace=`, `PUT /v1/records?workspace=` with `base_version` version checks that answer 409 with the current record on a stale version, bearer-token auth with 401 otherwise), `tipple sync connect <url> <token> [--workspace <name>]` stores the hub in `[sync_server]`, and `tipple sync upload` / `tipple sync download` push local settings and sessions to the hub or apply hub records locally, keeping the local copy and writing `<name>.sync-conflict` when both sides changed.
- Prompt snippet library: built-in `explain`, `review`, `tests`, `refactor`, and `commit` snippets plus user snippets from `$XDG_CONFIG_HOME/tippletree/snippets/*.md` and `.tippletree/snippets/*.md` (project overrides global/built-in), with `$ARGUMENTS` expansion, `tipple snippets list|show`, and chat/TUI `/snippet <name> [args]`.
- Failure log analyzer: `tipple failure-log [file|-] [--context N] [--top N] [--json]` parses Rust panics and backtraces, Cargo test failures, Python tracebacks, JavaScript/TypeScript stacks, Go panics, and compiler error locations, resolves frames to workspace source with surrounding context and the last commit per file, ranks the likely culprits, and never fails on garbage or empty input.
- Custom tool DSL: tool files at `$XDG_CONFIG_HOME/tippletree/tools/<name>.toml` (global) and `.tippletree/tools/<name>.toml` (project) define a custom tool with `description`, `command` (shell line or argv), `parameters` JSON schema, `timeout`, `permission`, and `env_allowlist`; the file stem names the tool, project overrides global, and `[tools.custom]` wins on clashes; the registry loads them beside `[tools.custom]` entries, and `tipple tools [list [--json]|validate [file]|new <name> [--dir <path>]]` lists, checks, and scaffolds tool files.
- Smoke test script: `scripts/smoke.sh` builds `tipple-cli` and exercises
  `init`, `config validate`, `sessions list`, `docs check`, `man`, and
  `doctor` in an isolated temporary home, failing on any non-zero exit.
- Changelog generation: `tipple changelog` reads git history and renders a
  markdown section grouped into `### Added`, `### Changed`, `### Fixed`, and
  `### Removed` from the repository's `Added for ...` subjects, conventional
  commit prefixes, and plain verbs, turning trailing `(#123)` numbers into pull
  request links when a repository URL is known and skipping merge commits
  unless `--include-merges` is passed; `--from`, `--to` (default latest
  tag..HEAD), `--version`, `--date`, `--repo-url`, `--write`, `--output`, and
  `--json`; `--write` replaces an existing `## Unreleased` section in place and
  inserts versioned sections under the `# Changelog` title, using the
  `[changelog]` config (`file`, `repo_url`).
- Release assistant: `tipple release` reads the version from the manifest,
  computes the next version from `--bump patch|minor|major` or `--version`,
  drafts the changelog section for the commits since the latest tag (or
  `--from`) and GitHub-ready release notes with a compare link, and prints the
  plan without touching files; `--apply` rewrites the manifest version, inserts
  the changelog section, writes `--notes-file`, commits, and creates the tag
  (`--date`, `--repo-url`, `--no-commit`, `--no-tag`, `--no-changelog`,
  `--allow-dirty`, `--json`), refusing to apply on a dirty working tree;
  `[release]` config (`tag_prefix`, `version_file`, `changelog_file`, `commit`,
  `tag`, `commit_message`).
- Team workspaces: `tipple workspace init <name>` creates a shared folder and stores `[workspace] path`, `tipple workspace share <session-id>` copies a session into it, `tipple workspace sessions [--import]` lists or imports shared sessions, `tipple workspace memory [--add <text>]` manages shared memory entries, `tipple workspace permissions [<tool> allow|ask|deny]` manages the shared tool policy, and `tipple workspace apply` imports new sessions, merges shared memory into the global memory file, and applies shared permissions to `[tools]`.
- Per-repo review checklist: `.tipple/review.md` bullet/numbered/checkbox lines become numbered items (`R1`, `R2`, ...) that are appended to the agent system prompt and included in the second-opinion review prompt (unmet items reported as `high` findings prefixed with the item id); `tipple checklist [--json] [path]` prints the active items; documented in docs/review.md.
- Multi-workspace dashboard: `tipple dashboard [path...]` shows repositories
  side by side, combining each repo's health report with session activity
  (session count, messages, spend, tokens, last active time), hotspots, and
  recent sessions from the session store and usage ledger, with `--days`,
  `--limit`, `--session-limit`, `--no-issues`, `--json`, and a self-contained
  `--html` dashboard; documented in docs/health.md.

- Prompt-injection guard: untrusted content from `read`, `web_fetch`, `web_search`, and issue tools is scanned for instruction overrides, role overrides, system-prompt exfiltration, concealment requests, chat-template markers, hidden characters, and hidden HTML-comment instructions; flagged results are wrapped in an `<untrusted-content source="...">` block with a warning naming the rules, and `tipple safeguard check --injection <text> [--json]` scans text directly.
- Repository health dashboard: `tipple health [path...]` and the `repo_health`
  tool summarise test files and cases per language, coverage from existing
  reports (`coverage/coverage-summary.json`, `coverage.json`, `coverage.out`,
  `lcov.info`), dependency counts and lockfile age, open issues from `gh issue
  list`, and git churn hotspots over a rolling window (`--days`, `--limit`,
  `--no-issues`, `--json`, and `--html` for a self-contained multi-repo
  dashboard); documented in docs/health.md.
- Secret manager lookups: `[secrets] provider = "auto"|"onepassword"|"bitwarden"|"off"` and `[secrets] refs` map a provider to `op://vault/item/field` (1Password `op read`) or `bw:<item>` / `bw:<item>:<field>` (Bitwarden `bw get`), resolved after the OS keychain and before `providers.<name>.api_key`; `tipple auth status` shows `1password (…)` / `bitwarden (…)` sources and `tipple config validate` checks the provider name and reference format; documented in docs/secrets.md.
- Approval telemetry: the TUI and app-server record every `ask` decision (tool, pattern, decision, source) to `<state dir>/approvals.jsonl`, and `tipple approvals [--threshold N] [--apply] [--json] [--clear]` summarizes them and suggests `[tools.rules]` policy rules for tools and patterns approved repeatedly with no denials.
- "Fix my last command" shell helper: the shell tool records failing commands
  to `<state dir>/last-error.json` and `tipple fix-last [--dry-run] [--run]
  [--json]` explains the failure and proposes a corrected command; `tipple
  record-last` and `tipple shell-hook bash|zsh|fish` capture failures from a
  real terminal.
- Benchmark runner: `tipple bench run [suite] --models provider/model,...` scores candidate routes on an eval suite from your own repo (built-in or `.tippletree/evals`), ranking by pass rate, then cost, then average case duration; runs are saved under `<state dir>/bench/`, `tipple bench report [id] [--json]` prints them, and `tipple bench pick [--role] [--apply]` picks the best route per role and writes `roles.<role>.provider` / `.model` into `config.toml`; documented in docs/bench.md.
- Session tags, pinning, folders, and transcript bookmarks: `tipple sessions
  tag|untag|pin|unpin|folder|bookmark|bookmarks|unbookmark` with `--tag`,
  `--folder`, and `--pinned` filters on `tipple sessions list`; pinned sessions
  sort first; the TUI session picker pins (`p`), tags (`t`), and files (`f`)
  sessions and shows markers and metadata; `b` bookmarks the last reply or
  selected transcript block and `B` jumps to the next bookmark, with `★`
  markers in the transcript.
- Capability probing: the `probe_capabilities` agent tool reports context window, max output tokens, tool-calling support, image input support, and pricing for a provider/model pair using the curated catalog; documented in `docs/capabilities.md`.
- Consensus edits: `[second_opinion] consensus = true` gates `write`, `edit`, and `apply_patch` (configurable via `consensus_tools`) on approval from a different reviewer model route before the tool runs, returning the rejection reason to the agent; `block_on_unavailable` controls fail-closed behavior when no reviewer route is reachable.
- Offline mode: `--offline`, `TIPPLETREE_OFFLINE=1`, or `[general] offline = true` refuses network tools (`web_search`, `web_fetch`, issue tracker), disables update checks, and allows only local model providers (`ollama` or a localhost `base_url`); `tipple config set general.offline true` edits the setting.
- Update channels: `[general] update_channel = "stable" | "beta" | "nightly"` (edited with `tipple config set general.update_channel`) and `tipple update --channel <name>` select which GitHub releases the updater and TUI update notice consider; `stable` accepts published releases only, `beta` adds `-beta`/`-rc` pre-releases, and `nightly` accepts nightly pre-releases too.
- Failure triage: failed `shell` commands append a `[failure triage] <category>: <summary>` line, and the `triage_failure` agent tool classifies build, test, permission, missing-dependency, network, timeout, not-found, and runtime failures with next-step hints; documented in `docs/failure-triage.md`.

- Built-in premade agents embedded in the binary: `general`, `build`, `plan`, `explore`, `debug`, `review`, `test`, `docs`, `refactor`, `git`, `security`, `explain`, `perf`, and `migrate`, each with a tight system prompt, tool allowlist, permission posture, and default model role; `tipple agent list`/`show` report `builtin` vs user file sources, the agents appear in the TUI/chat switcher, and same-name user files override them.
- WASM plugin API: enabled plugins can declare `[[tools]]` in
  `.tipple-plugin.toml` (name, description, relative `wasm` module, optional
  `input_schema`, `timeout_ms`); tools run in a wasmtime sandbox without host
  imports, with fuel limits and a JSON request/response ABI (`tipple_alloc`
  plus `tipple_tool` over exported linear memory), and register alongside
  built-in tools without replacing existing names.
- Project knowledge base: `tipple knowledge add|search|remove|ingest` stores
  tagged facts and Markdown/reStructuredText/text doc chunks in
  `.tippletree/knowledge.json` (global entries in
  `$XDG_CONFIG_HOME/tippletree/knowledge.json`) with ranked retrieval over
  text, tags, and sources; the `knowledge` agent tool exposes the same
  `add`/`search`/`list`/`remove`/`ingest` actions and re-ingesting a changed
  file replaces its stale chunks.
- Generated PR narrative: `tipple pr narrative [--base ref] [--issue ref] [--title text] [--verify step] [--out file] [--json]`
  turns the branch diff into a pull request body — commits, changed files
  grouped by area with line counts, verification steps inferred from the
  changed crates (workspace tests, `check-core-panics.py`, CI watch hint),
  risk notes for workflows, config surface, security-sensitive paths,
  dependency manifests, large removals, and broad change sets — and links an
  issue from `--issue` or an issue code in the branch name (`Fixes TIP-13` /
  `Closes #12`); `tipple pr create` now defaults to this body, chat has
  `/pr narrative`, and the app-server exposes `pr/narrative` with a
  `pr/narrativeReady` notification.
- `tipple stats [--days N] [--json]` cost analytics over the usage ledger:
  spend, input/output and cache tokens, requests, distinct sessions, cost and
  token averages, the peak day, a daily spend series with bars, and model and
  provider shares for the rolling window (default 30 days).

- Commit style learning: `tipple commit-style [--limit n] [--suggest path...] [--write] [--json]`
  analyses non-merge history for conventional commits, house prefixes (`Added
  for`, `Changed for`, `Edited for`), subject length, capitalisation,
  verb-first phrasing, bodies, and trailers; suggests a matching subject for
  changed files and can write the learned template into `TIPPLE.md`
  (`commit subject:`) so `tipple pr create` follows it; chat has
  `/commit-style`, and the app-server exposes `commit/style`.
- Commit signing and branch protection awareness: `tipple signing status` and
  `tipple signing setup [--format ssh|gpg] [--key <path-or-id>] [--email <addr>]`
  create an ed25519 SSH signing key with an `allowed_signers` file or wire a
  GPG key, and report format, signing key, `commit.gpgsign`, tool availability
  and readiness notes; `tipple protect [branch] [--repo] [--json]` reads GitHub
  branch protection (required checks, required reviews, admin enforcement,
  force-push/deletion rules), and `tipple pr create` prints a `note:` about the
  base branch's required checks or reviews; chat has `/signing` and `/protect`;
  the app-server exposes `signing/status` and `protection/check` (with a
  `protection/checked` notification).
- Settings and session sync through a git remote of your own: `tipple sync`
  (pull then push), `tipple sync pull|push|status`, `tipple sync remote <url>`
  and `--json`, storing a redacted `config.toml` (credentials replaced with
  `<redacted>`, `secrets.toml` never synced), `tui.toml`, `memory.md`, agent,
  command, and skill definitions, and JSONL session transcripts in a local
  clone, with per-file last-synced hashes, local-wins conflict copies, and
  `[sync]` config (`remote`, `branch`, `settings`, `sessions`).
- Safe mode for untrusted repositories: `--safe`, `[safe_mode] enabled = true`
  (`tipple config set safe_mode.enabled true`), `TIPPLE_SAFE_MODE=1`, or a
  `.tippletree/safe-mode` marker file denies network tools and shell network
  commands (`curl`, `wget`, `git push`, `mcp__*`, …), blocks package installs
  (`npm`/`pip`/`cargo`/`apt`/`brew`/`docker`/…), and confines writes to the
  workspace by ignoring `allow_path` exceptions for writes and checking shell
  redirects and file-writing commands; subagents inherit the mode; documented
  in docs/safe-mode.md.
- Explain hotkey: `Ctrl+Shift+E` (or `/explain [text]`, or `e` in visual mode)
  sends the selected transcript blocks, the composer draft, or the last tool
  command to the agent as an "Explain this" prompt, fenced as code; while a
  turn is streaming the prompt is placed in the composer, and the keybinding is
  remappable as `explain_selection`.
- Environment recipes: `.tippletree/env.md` markdown recipes (level-2 headings
  with fenced shell steps and descriptions) load from the workspace or nearest
  ancestor, are listed compactly in the agent system prompt, and are exposed
  through `tipple env list|show <name>|run <name> [--dry-run]`; `tipple init`
  creates a template env file; documented in docs/env.md.
- Man pages for every subcommand: `tipple man [command...]` prints a roff page
  for `tipple(1)` or any nested subcommand (`tipple man sessions export`),
  `--list` lists every page name, and `--dir <path>` writes all pages as
  `NAME.1` files; the generated pages cover the live command tree and the
  install script writes them into `~/.local/share/man/man1`.
- Keybinding presets: `vim`, `emacs`, and `chrome` profiles for the TUI via
  `[keys] preset = "<name>"` (per-action overrides still win) or
  `tipple keys preset list|<name>|default`; function keys `f1`–`f12` are
  accepted in chords, and `tipple config set keys.preset <name>` validates the
  preset name.
- Local model support: the keyless `llamacpp` provider joins `ollama` for
  llama.cpp `llama-server` and Ollama servers, with a `[local]` config table
  (`runtime`, `base_url`, `model`, `model_path`, `binary`, `gpu_layers`,
  `ctx_size`, `threads`, `flash_attn`, `extra_args`) that sets the local
  endpoint and GPU offload flags; `tipple local status [--json]` probes the
  server and shows models, loaded VRAM, and offload settings, `tipple local
  launch [--dry-run]` starts `llama-server` with `-ngl`, `--ctx-size`, `-t`,
  and `--flash-attn` (or `ollama serve` with `OLLAMA_HOST`), and `tipple local
  use` routes the default provider and model at the local server.
- Release builds for every desktop target: the Release workflow builds
  Linux x86_64 and aarch64, macOS aarch64 and x86_64, and Windows x86_64 on
  tag pushes, packages each as a `.tar.gz` (`.zip` on Windows) with a
  `.sha256` beside it, and publishes them with a combined `SHA256SUMS`;
  `scripts/install.sh` picks the archive from `uname` (with
  `TIPPLETREE_ARCHIVE` override), verifies it with `sha256sum` or `shasum`,
  and links `tt`; docs/install.md documents manual install and Windows.
- `tipple explain [path] [--json] [--ask <question>]` repository onboarding
  command: scans languages, top directories, manifests with build/test
  commands, entry points, tests, docs, CI workflows, and project guidance;
  `--json` prints structured output and `--ask` runs a read-only `explore`
  agent turn grounded in the overview.
- MCP server catalog: `tipple mcp catalog [query] [--json]` browses a built-in
  registry of well-known MCP servers (reference filesystem, git, memory,
  sequential-thinking, time, fetch, and everything servers, plus Playwright,
  Brave Search, GitHub's hosted endpoint, Sentry, and Slack) with transport,
  command or URL, required variables, and tags; `tipple mcp install <name>
  [--alias <server>] [--env KEY=VALUE]...` adds an entry to `[mcp]`, refusing
  with the missing variable names when a token is absent and substituting
  `${VAR}` placeholders in arguments, URLs, and headers.
- Issue-to-PR pipeline: `tipple ship <issue>` reads an issue (or picks the
  next open one with `--pick` and `--label`), runs a planning stage whose
  numbered steps become the change list, implements the plan with the agent,
  runs `--test-command` before opening anything, and opens a pull request
  through the auto-PR flow with a title from the issue, a Summary / Changes /
  Verification body, and `Closes #<number>`; a failing test command stops the
  pipeline with the tail of its output and leaves no pull request; `--plan-only`,
  `--no-plan`, `--draft`, `--no-pr`, `--provider`, `--model`, `--max-turns`,
  `--json`; `[issue_pr]` config (`plan`, `test_command`, `draft`, `labels`,
  `branch_prefix`).
- Test-generation mode and coverage-guided test writing: built-in `testgen`
  agent (selectable via `tipple run --agent testgen`, chat/TUI `/agent
  testgen`, `tipple serve --agent testgen`, and as a subagent type) that
  writes or updates test files without changing production sources;
  `tipple testgen [paths] [--top N] [--target PCT] [--dry-run] [--no-verify]`
  ranks the least-covered source files with their uncovered line ranges, runs
  the `testgen` agent on that gap report, and reports the before/after
  coverage delta and improved files; the `coverage` tool and parsers now
  return per-file uncovered line `gaps` (llvm-cov segments, coverage.py
  `missing_lines`, Go cover blocks) and parse custom coverage commands
  automatically.
- `tipple commit` with a built-in secret scan: blocks commits when the staged
  diff contains AWS keys, GitHub/Slack/Stripe/OpenAI/Anthropic/Google/npm
  tokens, JWTs, private key blocks, or high-entropy `password`/`token`/`secret`
  assignments, masking every value (inline `tipple:allow-secret` skips a line);
  flags `-m`, `--all`, `--scan-only`, `--allow-secrets`, `--sign`, `--json`;
  chat/TUI `/commit`; `secret_scan` agent tool and secret scanning inside
  `git_commit`; app-server `commit/scan` and `commit/create` with
  `commit/scanned` and `commit/finished` notifications; `[commit]` config
  (`scan_secrets`, `allow_secrets`, `stage_all`, `sign`).
- Live preview: the `preview` agent tool and `tipple preview
  list|start|stop|output` start a dev server as a background job, detect its
  port from `--port` or common dev-server output (`http://localhost:5173`,
  `0.0.0.0:8080`, `[::]:9000`), wait until the port accepts connections, and
  hand back the URL; previews persist under `<state dir>/previews`, stop kills
  the job, output tails server logs, failed starts return early with server
  output, and `[tools.preview]` configures `ready_timeout_secs` and `host`.
- Session replay export: `tipple sessions export <id> --format cast` (alias
  `asciinema`) writes an asciinema v2 `.cast` recording of the stored session
  from its recorded event timestamps, with colored user prompts, assistant
  text, thinking, tool calls, truncated tool output, and usage lines for
  playback in `asciinema play` or any v2 player.
- Approval forwarding to a phone: `tipple serve --web` registers each
  `permission/request` as a forwarded approval, pushes its mobile `/approve`
  link through an ntfy topic or generic JSON webhook (`[approval_push]`
  `enabled`, `provider`, `url`, `public_url`, `timeout_secs`), and serves
  `/approve`, `GET|POST /api/approval`, and `GET /api/approvals` so the phone
  can Approve once, Always allow, or Deny through the same approval gate; the
  desktop approval modal shows the phone link and push status, expires
  unanswered approvals as a deny, and streams `approval/pending`,
  `approval/pushed`, and `approval/resolved` events.
- OS keychain for API keys and config profiles: `tipple auth set` stores keys in libsecret (`secret-tool`) or the macOS Keychain with a `0600` `secrets.toml` fallback, `auth status|remove|migrate` report and manage sources, and plaintext keys move out of `config.toml`; named profiles (`profiles/<name>.toml` overlays) switch per project via `.tippletree/profile`, `--profile`, or `general.profile` with `tipple config profile list|show|create|use|off|set|delete`; TUI, chat, and `tipple serve` hot-reload config edits with validation, keeping the last good config and reporting invalid edits (`config/reloaded` / `config/error`).
- `ast_edit` now checks its targets with the sandbox's write mode before
  renaming or replacing and writes through `write_file_no_follow`, so read-only
  and sensitive paths stay off limits and a symlink swapped in after the check
  is not followed.
- Remote execution backends: `[remote]` config with `local`, `docker`, `devcontainer`, and `ssh` targets; the `shell` tool routes commands through the configured target; devcontainer discovery (`image`, `build`, `workspaceFolder`, env, mounts), one-off `docker run` or `docker exec` into an existing container, SSH with optional `rsync` workspace sync, and `tipple remote status|run|sync` CLI commands.
- Semantic code search: `semantic_search` tool, `tipple search --semantic <query>` (`--rebuild`, `--json`), and a semantic mode toggle in the TUI search overlay; symbol-aware code chunking, a lazy incremental index under the state directory keyed by canonical repo (gitignored, binary, symlink, and oversized files skipped), optional local embeddings via Ollama/llama.cpp with a deterministic offline token/symbol ranking fallback, and `[semantic_search]` config.
- Role-based model routing (`[roles]`): planner, coder, summariser, and subagent defaults plus per-tool overrides, provider/model/reasoning route selection, ordered fallback chains with short backoff for rate limits/5xx/timeouts/context overflow, non-fallback auth reporting, cost-aware summariser defaults, `tipple models roles`, and role details in `tipple config show`.
- Worklog and time tracking: `tipple worklog start|stop|add|list|summary|status`
  records time per task and session in `<state dir>/worklog/` (one active timer,
  manual minute entries with notes, filters by session, task, and days, and
  totals grouped by task and session, with `--json` output).
- Config migration: `tipple migrate [--global] [--apply] [--force] [--json]`
  imports `CLAUDE.md`, `.claude/CLAUDE.md`, `.cursorrules`,
  `.cursor/rules/*.mdc`, `AGENTS.md`, `.github/copilot-instructions.md`, and
  Codex `.codex/config.toml` (`model`, `model_provider`, `mcp_servers`) into
  `TIPPLE.md` and `config.toml`, skipping content that is already present and
  reporting unmapped keys.
- Repository conventions discovery: `tipple conventions [--apply] [--json]`
  detects languages, build/test/lint/format commands from Cargo, Node, Python,
  Go, and Makefiles, config files, CI workflows, and commit style from recent
  git history, then writes a marked `## Repository conventions` block into
  `TIPPLE.md` (replaced in place on re-run).
- `tipple run` one-shot agent runs with `--model`, `--provider`, `--cwd`,
  `--max-turns`, `--resume`, `--agent`, `--demo`, and `--json` event output,
  streaming text, tool activity, and per-run token usage.
- `tipple` interactive TUI, `tipple models`, `tipple auth set|status`,
  `tipple config`, `tipple doctor`, `tipple update [--check-only]`, and
  `tipple completions`.
- Issue tracker tools: GitHub Issues (authenticated `gh`, else the REST API with
  `GITHUB_TOKEN`/`[issues] github_token`) and Linear (GraphQL with
  `LINEAR_API_KEY`/`[issues] linear_api_key`): list/search, read one with
  comments, create, comment, label, assign, and close via agent tools
  (`issue_list`, `issue_show`, `issue_create`, `issue_comment`, `issue_close`,
  `issue_label`, `issue_assign`), `tipple issue list|show|create|comment|close|label|assign`,
  chat/TUI `/issue <n>` (loads into context), and app-server `issue/*` methods
  with `issue/listed`, `issue/loaded`, `issue/created`, `issue/commented`, and
  `issue/closed` notifications; `[issues]` config with redacted secrets and
  friendly missing-auth errors. Issue triage: `tipple issue triage` and the
  `issue_triage` tool label, detect duplicates, pick an assignee, and propose
  a plan from `[issues.triage]` rules, with `--apply` writing labels,
  assignment, and the plan comment (`--no-comment` skips the comment).
- CI watch loop: `tipple ci watch <number>` (plus chat/TUI `/ci watch <n>` with a
  TUI status-bar indicator and app-server `ci/watch` with `ci/status`,
  `ci/failure`, `ci/fix`, `ci/result` notifications) polls a PR's check runs,
  reports state changes, fetches failing job logs, maps failures to files and
  tests, and attempts fixes on the branch with `[ci_watch]` (`enabled`,
  `poll_interval_secs`, `max_attempts`, `react_to`, `auto_push_fixes`,
  `fix_command`) — stopping at the attempt cap, when a fix makes no changes, or
  when no automatic fix applies; `--once`, `--no-fix`; reports plainly when the
  repository has no workflows instead of polling.
- PR review assistant: `tipple pr review <number>` (plus chat/TUI `/pr review <n>`
  and app-server `pr/review` with `pr/reviewStarted`, `pr/reviewItem`,
  `pr/reviewApplied`, and `pr/reviewFinished` notifications) groups review and
  issue comments by file and line, honours `[pr_review]` (`enabled`,
  `max_comments`, `auto_apply`, `ignore_users`, `ignore_resolved`,
  `request_review`) to skip bots and resolved threads, dry-runs by default,
  and with `--apply` applies GitHub suggestion blocks on the current branch,
  commits, pushes, replies in-thread, resolves threads, and re-requests review
  from reviewers who requested changes; never switches branches, force-pushes,
  or pushes to a fork's branch.
- Auto-PR: `[auto_pr]` config (`enabled`, `branch_prefix`, `draft`, `base`,
  `labels`, `run_on_finish`), `tipple pr create` with generated summary and
  verification body, `TIPPLE.md` commit-subject/PR-footer conventions, default
  branch protection with fresh branch creation, no force-pushes, `gh`
  unavailable/unauthenticated fallback instructions, existing-PR detection,
  `tipple run --pr`, TUI `/pr` and `/git pr`, chat `/pr`, and app-server
  `pr/create` with `pr/created` notifications.
- Session management: `tipple sessions` with `--search` and `--cwd` /
  `--model` / `--since` filters, ranked full-text `tipple sessions search
  <query>` (BM25 over a local inverted index with snippets, turn numbers,
  phrase queries, `--limit`, `--json`), incremental index updates on writes,
  `tipple sessions reindex`, `tipple doctor` index reporting, TUI picker
  results that jump to the matching turn, `sessions export` (JSON or
  markdown), `sessions import`, and `sessions prune --older-than <days>`.
- Transcript diffing: `tipple sessions diff <left> <right>` compares two runs
  of the same task step by step (text, tool calls, tool results, optional
  thinking blocks) with aligned `same`/`changed`/`removed`/`added` entries,
  per-side message/step/turn/token/cost headers, `--only-changes`,
  `--include-thinking`, `--ignore-whitespace`, `--max-chars`, `--json`, and
  `-o file`; app-server `session/diff` exposes the same diff (`left`, `right`,
  `summary`, `entries`, plus `onlyChanges`, `includeThinking`,
  `ignoreWhitespace`) with a `sessionDiff` capability.
- `tipple skills [show <name>]` and `tipple hooks list`.
- Skills and plugins install: `tipple skills add <git-url> [--ref] [--force]` clones skills into the config skills directory with the commit pinned in `installed.json`, validates `SKILL.md` frontmatter, and pairs with `tipple skills list|remove|update`; `tipple plugins add|list|remove|enable|disable` manages `.tipple-plugin.toml` plugins (name, version, skills dir, optional hook entry points) whose enabled skills load through the skill loader and whose hooks merge into the hook engine. Safe relative-path validation, symlink skipping, and offline-friendly git errors; documented in docs/plugins.md.
- Eval harness (`tipple eval suites`, `tipple eval run <suite>`): TOML suites with seeded workspaces, per-case prompts, `file_exists`/`file_contains`/`file_not_contains`/`file_equals`/`output_contains`/`output_not_contains`/`command` checks, isolated temp workspaces, per-case duration/turns/tokens/cost output, `--filter`, `--json`, and embedded built-in `core` and `prompts` suites; project suites load from `.tippletree/evals/*.toml`; documented in docs/evals.md.
- Image input: `@image` and pasted paths in the TUI/chat, `Ctrl+V` clipboard image capture (wl-paste/xclip), image chips with dimensions/size and removal, `tipple run --image`, app-server `session/prompt` image params, provider base64 image parts with size limits, text-only model warnings/fallback, and path+hash session persistence.
- Web UI on `tipple serve --web`: embedded single-binary HTML/CSS/JS client served at `/ui` with token login, session list/new/resume, live SSE transcript and tool rows, image attachments, permission approval buttons, review-mode hunk approve/reject, workspace diff view, background jobs, and a model/token/cost status bar; HTTP bridge over the existing JSON-RPC app-server, localhost bind by default, authenticated API/SSE routes, and exposure guidance for `--host 0.0.0.0`.
- Interactive Git surface in the TUI and chat: `/git` actions for status, stage/unstage, hunk and line staging, confirmed discard, commit/amend with generated messages, branch list/checkout/create/delete, stash push/list/pop/apply/drop, fetch/pull/push, optional `gh` PR creation, log/blame, and conflict inspection/resolution; the Git side panel now shows branches with ahead/behind counts, stashes, and in-progress operations/conflicts.
- Long Session mode (`[long_session]`, `tipple run --long`, `tipple sessions long <id>`): bounded autonomous runs with start time, minimum/maximum duration, tick cadence, check-ins, per-turn/total budget caps, goal/no-progress/error-loop stops, persistent JSONL logs and markdown reports, resumable state, and a TUI status-bar countdown.
- `tipple init [path] [--global] [--force]` scaffolds project `.tippletree/` directories, `memory.md`, and `TIPPLE.md` (or global config files) without overwriting existing files unless forced; the context loader prefers `TIPPLE.md` and still reads legacy `TIPPLETREE.md` and `AGENTS.md` files when absent.
- Review mode (`[review]`): hunk-by-hunk approve / reject / edit of pending `write`/`edit` changes before they land, with a TUI overlay and an interactive `tipple chat` gate, plus `auto_approve` to skip the prompt.
- Session forking: `tipple sessions fork <id> [--at-turn <n>] [--name <label>]` copies a session at a user turn into an independent branch (keeping cwd, model, agent mode, and a parent `fork` event), `tipple sessions forks <id>` lists forks, and `tipple sessions compare <a> <b>` shows last answers, changed files, usage, and cost; chat and TUI add `/fork [label]`, chat adds `/forks` and `/compare`, and app-server adds `session/fork`, `session/forks`, `session/compare` with a `session/forked` notification.
- Attach to running sessions: `tipple sessions list --live` shows active sessions (pid, host, model, status, attached clients) from a live registry written by servers; `tipple attach <id>` connects over the `tipple serve --web` bridge to stream the transcript and turn events, accept prompts into the same session (last-writer-wins with a transcript note), and `/detach` leaving the session running; app-server adds `session/live`, `session/attach`, `session/detach` and `session/attached`/`session/detached`/`session/writer` notifications.
- Second-opinion review gate (`[second_opinion]`): configurable reviewer route (via model roles/fallback chain), trigger modes (`always`, `diff_threshold`, `commit_or_pr`), structured severity/file/line findings appended to transcripts and emitted as app-server events, TUI/web dialogs for resolving or overriding blocking findings with a logged reason, `tipple run --override-second-opinion`, and manual `tipple review --diff`; unavailable or timed-out reviewer routes degrade to warnings.
- Lifecycle hooks (`[[hooks.entries]]`) for session start, prompt submit, pre/post tool use, permission decisions, and agent stop, with JSON stdin payloads, tool matchers, exit-code pass/block/warn semantics, stdout context injection, timeouts and output caps, and `tipple hooks test <event> [--tool <name>]`.
- File checkpoints: `tipple undo [--list|--all] [--session <id>]`.
- Global `--agent`, `--demo`, and `--theme` flags.
- Subagents: `task`/`parallel_tasks` child runs with parent-linked sessions, final-report-only return, configurable max turns/timeout, nesting depth cutoff, sandbox/permission narrowing, child usage/cost folded into parent totals, streamed TUI cards, `tipple run` stderr status lines, app-server events, `/subagents` in chat, and `tipple run --subagent <agent>`.
- Policy presets and tool-call audit log: `[policy] preset = "strict" | "balanced" | "yolo"` sets a baseline of tool permissions, Safeguard mode, subagents, and auto-PR (applied at load after profiles, explicit settings win); `[audit]` writes every tool call with its allow/ask/deny decision, session, truncated arguments, and denial reason to JSONL, read back with `tipple audit-log [--tail N] [--tool NAME] [--json]`.
- Watch mode: `tipple watch <command>` re-runs a failing test or build, hands the tail of the failure to the agent (or a `--fix` shell command) and repeats until green, with `--max-attempts`, `--timeout-secs`, `--no-agent`, early stop on unchanged output, and a per-attempt transcript.
- Swarm mode: a file-backed shared task board (`T-N` tasks with status, owner, branch, notes) and a FIFO merge queue (`Q-N` items); `swarm_board` and `swarm_queue` agent tools, `tipple swarm board|add|claim|done|release|next|queue|push|merge|cancel`, and `tipple swarm merge` landing queued branches with `git merge --no-ff` while aborting and recording conflicts as failures.
- Agent teams: named teammate rosters under `[teams.<name>]` with `[[teams.<name>.members]]` (`name`, `agent` type, `description`, `model`, `max_turns`); the loop registers `team_task` (dispatch to one teammate, which keeps its conversation between calls unless `reset=true`) and `team_parallel` (concurrent members capped by `subagents.max_parallel`), builds the roster into the orchestrator's system prompt, and adds `tipple run --team <name>` plus `tipple team list|show`.
- User-defined agents (`agents/*.md` with name/description/model/provider/tools/mode/permissions frontmatter) and custom slash commands (`commands/*.md` with description/agent/model and `$ARGUMENTS`/`$1` placeholders), with `tipple agent list|show`, project-over-global precedence, warning-only handling of bad/duplicate files, and resolution in TUI, chat, and `tipple run /name args`.
- MCP support: `[mcp.<name>]` stdio and streamable HTTP server config (legacy `[mcp.servers.<name>]` also accepted), namespaced `mcp__<server>__<tool>` registration with schema passthrough and permission/sandbox gating, per-server timeouts, clean shutdown, and `tipple mcp list|add|remove|test` CLI commands.
- Self-updater flow: `tipple update` checks GitHub Releases, stages into `~/.local/state/tippletree/update/` with `SHA256SUMS` verification, re-execs `--apply-update <staged>` (checksum re-verified, atomic swap with backup), and the new binary `--verify-update` reports health and cleans up; `--check` (alias `--check-only`) reports without downloading.
- `tipple chat` and `tipple -i`: a line-based interactive REPL with `›` prompt, streaming assistant text, one-line tool statuses, token/cost footers, multiline input via trailing backslash or open code fences, slash commands (`/model`, `/agent`, `/compact`, `/sessions`, `/resume`, `/new`, `/help`, `/quit`), persisted/resumable sessions, and Ctrl+C turn cancellation inside the chat.
- Config schema versioning (`config_version = 1`) with in-memory upgrade for unversioned files and `tipple config migrate` writing the upgraded file with a `config.toml.bak` backup.
- `tipple config validate` (provider names, budgets, key chords, rule globs, theme, editor with key-path errors and non-zero exit), `tipple config show` (redacted secrets), and `tipple config set <key> <value>` for common scalar settings.
- Friendly provider/loop error mapping with actionable messages, TUI error cards, class-specific `tipple run` exit codes, and `--verbose` raw detail.
- OpenAI and Anthropic message-format session exchange:
  `tipple sessions export <id> --format openai|anthropic` writes Chat
  Completions messages (with `tool_calls`/`tool` messages) or an Anthropic
  Messages document (top-level `system`, `text`/`tool_use`/`tool_result`
  blocks), and `tipple sessions import <file> [--format auto|json|openai|anthropic]`
  imports message files back into a new session with auto-detection.
- Self-contained HTML transcript export via `tipple sessions export --format html` and TUI `/export html`/`.html` paths.
- Customizable `[keys]` TUI keybindings with validation, conflict warnings, `tipple keys` listing and `tipple keys set`.
- Multi-session tabs with per-tab workers streaming concurrently, Ctrl+T/Ctrl+W/Alt+1..9/Ctrl+Tab switching, and per-tab transcript, draft, and scroll state.
- Workspace search overlay (`Ctrl+Shift+F`, `/search <query>`) with
  background search, glob/case filters, grouped capped results, and open at
  line.
- Open transcript file references (`Enter`/`o`) and `/open <path>[:line]` in
  the configured editor, plus a files-touched list in the Files panel.
- Edit and resend the last user message (`Up` on empty composer, `/edit`),
  `/rewind [n]` picker with session truncation and checkpoint revert offer,
  and `tipple run --resume <id> --rewind <n>` CLI parity.
- Optional file logging via `--log-level` and `[general] log_level`/`log_file`
  with rotating, secret-scrubbed logs, panic crash reports under the state
  logs directory, and doctor reporting of the log dir and last crash.
- `tipple themes list` showing built-in and custom themes with their source,
  plus the `themes` starter template written on first use.
- TippleTree Safeguard: a built-in, deterministic safety layer that blocks
  offensive security work (password/hash cracking, exploitation tooling,
  third-party network scanning, malware/ransomware, credential theft and
  phishing, DDoS) at the user prompt and every tool call; rule-named
  explanations with legitimate alternatives; base64/hex/leet/Unicode/
  split-word obfuscation normalization; `[safeguard]` config (`mode`,
  `authorized_security_testing`, `exempt_hosts`), audit log under the state
  dir, `tipple safeguard status|check|log`, TUI banner plus confirmation
  dialog, and app-server `safeguard/blocked` events.
- Safeguard network egress: every shell command, background job, and URL
  fetch is checked for outbound transfers (curl/wget uploads, scp, rsync,
  nc, ssh, git push, package publishes, aws s3/gsutil/rclone, stdin
  pipelines) against `[safeguard.egress]` (`mode`, `allow_hosts`,
  `deny_hosts`, `secret_patterns`, `max_auto_approve_bytes`); secret-bearing
  payloads, repo files, publishes, large payloads, and non-allowlisted hosts
  require one-time confirmation that names the destination, byte count, and
  files; deny-listed hosts are blocked; decisions are written to the audit
  log; `tipple safeguard egress check <command>` / `--url` and richer TUI and
  app-server confirmation payloads.
- Toolchain bootstrap: the `toolchain_bootstrap` tool detects missing Rust,
  Node.js, Python, and Go toolchains, returns a rustup/nvm/uv/Go-tarball
  install plan first, runs installers only with `confirm: true` and an
  approved permission prompt, and re-checks `PATH` afterwards.
- Runtime detection: the `runtime_detect` tool scans nvm, pyenv, uv, rustup,
  and mise installs, reads project requirements from `.nvmrc`,
  `.node-version`, `package.json` engines, `.python-version`,
  `pyproject.toml`, `rust-toolchain.toml`, and `go.mod`, resolves the
  newest matching runtime, and wires the resolved toolchain onto `PATH`
  for test, build, and package tool commands.
- Fix-the-build loop: the `fix_build` tool runs the detected build check
  (cargo check, go build, tsc, ruff, npm run build), runs the project's
  auto-fixer between attempts (cargo fix, gofmt, eslint --fix, ruff
  --fix), and stops on a clean build, a repeated error signature, or the
  attempt cap with a per-step log and the remaining error lines.
- Test runner integration: the `test_run` tool detects cargo test, go test,
  vitest, jest, npm test, and pytest, forwards name filters and command
  overrides, and returns structured results with pass/fail/ignored counts
  and failing test names, files, lines, and messages.
- Package manager tools: `package_projects` detects manifests, package
  managers, lockfiles, and declared dependencies across cargo, npm, pnpm,
  yarn, uv, and pip; `package_add` and `package_remove` run the project's
  own manager behind an ask-permission confirmation, support dry-run
  planning, snapshot the manifest and lockfile and roll back on failure,
  report changed and created files, and keep `requirements.txt` in step.
- Background jobs: shell commands that outlive a turn and a restart, with a
  file-per-job registry under `<state dir>/jobs/` (id, command, cwd, pid,
  start/end time, status, exit code, output log), `tipple jobs
  list|show|attach|kill`, the model-facing `background_jobs` tool
  (`start`/`list`/`output`/`wait`/`kill`), a TUI Jobs side-panel tab
  (key `7`) with a running-jobs status-bar chip, and app-server
  `jobs/list`, `jobs/kill`, and `jobs/update` events.
- Documentation generator and doc-drift check: `tipple docs generate` writes
  `docs/reference/cli.md` from the clap command tree, `docs/reference/tools.md`
  from the built-in tool registry, and `docs/reference/slash-commands.md` from
  the TUI command table; `tipple docs check` (`--json`) reports stale or
  missing reference docs, broken relative markdown links in `docs/` and
  `README.md`, documented commands that do not exist, and commands that are
  missing from `docs/commands.md`, exiting `1` on drift; `tipple docs list`
  names the generated files. `tipple docs generate --check` reports stale
  reference files without writing, and the `docs_reference` integration test
  fails CI when the committed reference drifts from the CLI, tool registry, or
  slash-command table.
- Static docs site generator: `tipple docs site [--dir docs] [--out site]`
  renders every `docs/**/*.md` page plus `README.md` as `index.html`, with a
  sidebar navigation, a shared stylesheet, a `search-index.json` of page
  titles and headings, and relative `.md` links rewritten to `.html`.

### TUI

- Composer drafts are now preserved per session, so half-typed input returns when switching back to a session.
- Tool output now strips ANSI escape sequences and control bytes and treats carriage returns as line breaks, so escapes can no longer corrupt the transcript gutter.
- Reloading skills now closes the skill picker if no skills remain and clamps its selection when the list shrinks.
- The settings shortcut no longer fires while the session picker or slash-command palette is open, as well as the model picker.
- Refreshing the diff panel now resets the sidebar scroll so a shrunken diff no longer leaves the view offset past its end.
- Reloading the model list now clamps the model picker selection when the list shrinks.
- Refreshing session search results now clamps the highlighted row instead of leaving a stale selection past the end of the list.
- Starting a new user turn clears the previous friendly error card so a retry no longer leaves the old error visible in the status area.
- Toast banners are suppressed while the friendly error card is visible so a transient status toast cannot cover an error.
- Session picker rows truncate long session titles and metadata with an ellipsis inside the overlay border instead of overflowing or clipping.
- Up/Down composer cursor movement across multi-line input now targets display columns, so wide glyphs land on the matching visual column.
- Composer history recall preserves and restores the in-progress draft when navigating back past the newest history entry.
- Starting a new user turn clears the transient toast/notification banner so an old status message no longer outlives its turn.
- Long lines inside transcript code blocks now wrap within the transcript width (accounting for wide glyphs and the code gutter) instead of clipping at the right edge.
- The slash palette executes the highlighted full command when Enter is pressed on a partial filter (for example `/he` runs `/help`) and keeps typed arguments for commands that take them.
- Concurrent tool approval requests are queued instead of overwriting the approval overlay; answering one shows the next pending request in turn, and Ctrl+C cancels the turn and clears queued prompts.
- Notifications and sound: the TUI sends an OSC 777 desktop notification and
  rings the terminal bell when a long turn finishes or a tool approval is
  requested while the terminal is unfocused; `tui.toml` gains `notify_sound`
  and `notify_command` (with `TIPPLETREE_NOTIFY_TITLE`/`TIPPLETREE_NOTIFY_BODY`
  in the command environment), the settings overlay toggles notification
  sound, and `tipple notify [--title T] [--no-bell] <message>` sends the same
  notification from scripts and hooks.
- Streaming transcript with markdown rendering, syntax-highlighted code,
  collapsible reasoning, tool cards with status and elapsed time, and
  sticky-tail scrolling.
- Composer with full line editing, history, multiline input, bracketed
  paste handling, `/` command palette, command templates, and `@` file
  mention picker with capped `<file-context>` injection.
- Agent modes (`general`, `plan`, `explore`, plus custom agents) via
  `Ctrl+G` or `/agent`, with read-only plan/explore behaviour and a
  permission mode chip (`auto` / `ask` / `plan`).
- Slash commands: `/agent`, `/skill`, `/compact`, `/undo`, `/checkpoints`,
  `/diff`, `/copy`, `/tool`, `/export`, `/model`, `/sessions`, `/new`,
  `/settings`, `/theme`, `/find`, `/mouse`, `/animations`, `/clear`,
  `/help`, `/quit`.
- Session picker with titles, rename (`r`), delete (`d`), search with
  snippets, and export/import (`e` / `i`).
- Side panel (`Ctrl+B`) with Files, Diff, Todo, Usage, Git, Sessions, Jobs, and
  Map tabs, refreshed after workspace mutations, plus a background-jobs status
  chip; the Map tab (key `8`, palette **Panel: Map**) shows the repository map
  of ranked files with their symbols and dependencies.
- Settings overlay (`Ctrl+,`): theme, mouse capture, reduced motion,
  word wrap, notifications, permission mode legend, hooks and skills counts.
- Theme editor overlay (`/theme editor` or the palette's "Edit theme"): live
  preview over the 16 colour tokens, arrow-key lighten/darken, exact `#rrggbb`
  entry, rename, reset, and save to `themes/<name>.toml` with catalog reload
  and persistence.
- Inline image previews (`/images`): kitty graphics and sixel encoders in
  `tipple-term` (PNG decode, 216-colour sixel quantiser, chunked kitty
  transmit), protocol detection with `TIPPLE_TREE_IMAGE_PROTOCOL` override,
  and an overlay that draws the last attached PNG with its dimensions and
  protocol.
- PDF transcript export: `tipple sessions export <id> --format pdf -o
  session.pdf` and TUI `/export pdf` write a paginated A4 PDF (Helvetica and
  Helvetica-Bold, wrapped lines, per-turn headings, reasoning and tool calls,
  token/cost footer) with a built-in writer and no external tools.
- Interface i18n and accessibility: built-in English, Spanish, German, and
  French catalogs (`/language`, `TIPPLE_TREE_LANG`, `LC_ALL`/`LANG`) for the
  status bar, composer placeholder, and overlay titles; `/screen-reader`
  mode (high contrast, reduced motion, state-carrying title, reply
  announcement); and `NO_COLOR` monochrome rendering.
- Transcript find (`Ctrl+F`), visual copy mode (`y` via OSC 52), copy last
  reply (`Ctrl+Shift+Y`), and markdown export.
- Terminal integration: window title follows the session, and a long turn
  finishing while unfocused rings the bell and sends an OSC 777 notification.
- Update notice: a daily GitHub release check cached in the state dir and
  a status bar hint when a newer version is available (disable with
  `[general] check_for_updates = false`).
- Budget guardrails: configurable `[budget] warn_at` alert thresholds
  (default `[0.8]`, edited with `tipple config set budget.warn_at
  0.5,0.8,0.95`) each fire a warning notice once per session with a tinted
  status-bar cost, plus a stop notice naming the cap and how to raise it
  when a session or daily budget is hit.
- `/usage` command and Usage side-panel tab wired to the usage ledger, with
  today, last seven days, by-model, and by-provider totals and bar charts.
- Command palette (`Ctrl+P` or leader `Ctrl+X` then `p`): fuzzy search across
  slash commands, session actions, model switching, agents, skills, themes,
  side-panel tabs, and keybinding help, with recent choices first and shortcut
  hints; each item dispatches through the same path as its keybinding.
- Workspace switching: `/cwd [path]` and a workspace picker overlay (browse,
  parent, typed paths, fuzzy recent projects persisted in the state dir) start
  a new session rooted at the chosen directory; `tipple --cwd <path>` launches
  the TUI there, and the status bar shows the workspace name and git branch.
- Diagnostics tool cards render compactly with error/warning counts in the
  title, red error lines and yellow warning lines, and a status-bar marker
  for the last diagnostics run.
- `/memory` overlay listing global and project memory entries with scope
  tags, add (`a`, Tab toggles scope) and remove (`d`) keys, plus a Memory
  row with the entry count in the settings overlay.
- pty-driven TUI tests covering the demo flow, the help overlay, and
  terminal restore.
- Status bar with provider/model, agent and permission chips, session
  title, short workspace path, git branch and dirty count, and undo hint.
- Five themes, onboarding wizard, and per-message render caching that keeps
  long transcripts responsive.

### Core features

- Multi-repo workspace manifest: `.tippletree/repos.toml` lists the repositories of one workspace (`[[repo]]` with a unique `name`, a `path` relative to the workspace root, an optional `branch`, and an optional `role`) plus `[workspace]` defaults (`name`, `base`, `branch`); `tipple multi --list [--manifest <file>] [--json]` resolves each entry, reports the configured branch, the checkout's actual branch from `.git/HEAD`, and marks missing directories, and the loader rejects empty, duplicate, or invalid manifests with the manifest path in the error.
- Windows build: the eval process-group test and its `/proc` liveness helper in `part/cli/src/eval_commands.rs` are gated with `#[cfg(unix)]`, so the test that spawns `bash` no longer runs (and fails) on Windows now that the command builders compile there.
- Docs truth sweep for the tooling guides: `docs/packages.md`, `docs/testing.md`, `docs/fix-build.md`, `docs/runtimes.md`, and `docs/bootstrap.md` were checked line by line against `part/tools/src/{packages,test_runner,fix_loop,runtimes,bootstrap}.rs` and matched (constants, option names, detection markers, error strings, default permissions); `docs/smoke.md` was missing the `tipple completions <shell>` step that `scripts/smoke.sh` runs for bash, zsh, fish, powershell, and elvish, and now lists it.
- Tool argument validation: every tool call is checked against the tool's JSON schema before permissions are resolved or the tool runs, rejecting missing required arguments, wrong types, values outside an enum, unknown arguments, strings over 1 MiB, and over-deep nesting with an `invalid arguments for <tool>` error; covered by a table-driven test over every built-in tool in `part/tools/tests/input_validation.rs`.
- Semantic code search: the `code_search` tool and `tipple code-search` CLI
  build a cached tree-sitter symbol index (Rust, TypeScript/JavaScript, Python,
  Go) with per-file size/mtime tracking for incremental rebuilds, ranked
  matching across symbols, paths, and content lines, JSON output, and no
  network or embedding dependency; documented in docs/code-search.md.
- LSP client hardening and server map: `[[lsp.server]]` entries map file
  extensions to language server commands, args, and env with a configurable
  request timeout; the initialize handshake advertises references, rename, and
  code-action capabilities; timed-out requests send `$/cancelRequest` while the
  session stays usable; shutdown performs the `shutdown` request and `exit`
  notification with a bounded wait before killing the process; files with no
  configured or detected server get a message pointing at `[[lsp.server]]`.
- Persistent interpreter kernels: the `kernel` tool keeps long-lived `python`,
  `node`, or `ruby` sessions so variables and imports persist across calls,
  with per-call timeouts that stop a stuck session, `restart`, `list`, and
  `close` actions, captured stdout/stderr and trailing expression values,
  friendly errors when an interpreter is missing, and tests that skip when the
  binary is not installed; documented in docs/kernels.md.
- Subagent worker pool: `tipple_loop::WorkerPool` runs subagent workers with
  bounded parallelism, per-worker and total token budget caps, a structured
  `WorkerResult`/`PoolReport` schema, and a parent-side handle to cancel one
  worker, cancel all, or steer a worker with follow-up rounds; documented in
  docs/subagents.md.
- Hotspot analysis: the `hotspots` tool and `tipple hotspots [path] [--days N] [--limit N] [--json]`
  CLI rank source files by git churn times cyclomatic complexity computed from
  tree-sitter branch nodes for Rust, TypeScript/JavaScript, Python, and Go;
  documented in docs/hotspots.md.
- Browser automation: the `browser` tool drives a headless Chromium/Chrome
  session over the DevTools protocol with a built-in WebSocket client,
  supporting navigate, click, type, evaluate, text extraction, selector waits,
  viewport sizing, and screenshots (saved to disk and attached as images), plus
  attaching to an existing DevTools endpoint via `connect`; documented in
  docs/browser.md.
- Documentation lookup: the `docs_lookup` tool resolves Rust standard library
  items on doc.rust-lang.org (with prelude-name shortcuts and struct/enum/
  trait/fn/macro candidate probing), crate items on docs.rs (version and crate
  selection), and searches the project's own markdown docs; every answer cites
  its source URL or `path:line` heading, with HTML rendered to readable text
  and size/timeout caps; documented in docs/docs-lookup.md.
- Data tools: the `sql` tool runs queries against SQLite files (through
  `python3`'s `sqlite3`), PostgreSQL (`psql`), and MySQL (`mysql`), with
  `query`, `tables`, and `schema` actions, table/json/csv output, row caps, and
  timeouts; the `csv` tool summarizes CSV columns (type inference, nulls,
  distinct counts, top values, numeric stats), previews rows, and filters,
  sorts, and projects rows with numeric-aware comparisons and regex matching;
  documented in docs/data.md.
- Notebook tool: the `notebook` tool reads Jupyter `.ipynb` cells and stored
  outputs and executes code cells in order with the local `python3`, capturing
  stdout, stderr, the trailing expression value, and tracebacks; outputs and
  execution counts are written back to the notebook, execution stops at the
  first failing cell, and cell subsets plus `write_back = false` are supported;
  documented in docs/notebook.md.
- Blame the commit (auto-bisect): `tipple bisect --test "<cmd>"` and the
  `bisect` agent tool bisect first-parent history in throwaway git worktrees
  without touching the user's branch, auto-find a good revision when omitted,
  bound attempts with `--max-steps` and per-commit `--timeout-ms`, and return
  the culprit commit, patch excerpt, command steps, and `git revert` hint;
  documented in docs/bisect.md.
- Todo graph and planning mode: `todo` items take an optional `depends_on`
  list, the tool returns tasks in dependency order with `Ready:` and
  `Blocked: ... (waiting on ...)` markers, and cycles, self-dependencies, and
  unknown ids are rejected; the new `plan` tool creates a dependency-ordered
  plan (`create`), lists unblocked work (`next`), or shows the graph (`show`),
  and task dependencies persist in the session `todos` event; documented in
  docs/planning.md.
- Handoff notes: when a run stops at `max_turns` or a provider error switches
  the loop to a fallback model, the loop appends a short system note (reason,
  original goal, last tool result or assistant step, open todos) to the
  session and the running history, so the next turn or model continues from
  the right state instead of restarting; new `part/loop/src/handoff.rs` and
  documented in docs/architecture.md.
- Undo-aware sessions: `tipple rewind --list` lists a session's turns and
  `tipple rewind --turn <n>` rewinds it to the end of turn `n` in one step,
  dropping later messages, reverting every file checkpoint captured after that
  turn (new `CheckpointStore::revert_after`), and appending a `session_rewind`
  event; `--no-files` rewinds the conversation only and `--turn 0` rewinds
  before the first turn; documented in docs/commands.md.
- Patch-based edit loop: new `patch` tool that previews a unified diff by
  default (`apply` false returns per-file actions and the resulting diff),
  detects conflicts up front (hunk context mismatch, missing or existing
  targets, stale reads, sandbox escapes) and refuses the whole patch without
  writing anything, then applies multi-file adds, updates, renames, and
  deletes atomically with rollback of already-written files when a step
  fails; the loop treats `patch` like `write`/`edit`/`apply_patch` for
  checkpoints, diagnostics, and lint; documented in docs/patch.md.
- Tool output compression: the agent loop saves any tool result over
  `[tools.tool_output] max_chars` (default 20,000) to the `tool-output` state
  directory and hands the model a head/tail summary with the omitted line and
  character counts plus the stored id; the new `tool_output` tool (default
  allow) reads numbered line ranges, greps with a regex, or lists stored
  outputs, and `head_lines`/`tail_lines`/`compress` tune the split;
  documented in docs/tool-output.md.
- Test-impact mapping: the `test_impact` tool and `tipple impact [files...] [--json]`
  CLI map changed files (or the git working tree) to the tests likely affected,
  combining per-language test naming conventions, test-file heuristics, and the
  repository map's dependency graph (direct and transitive dependents);
  documented in docs/test-impact.md.

- Repository map: the `repo_map` tool, `tipple map [path] [--limit N] [--symbols N] [--json]`
  CLI, and TUI Map tab extract symbols (functions, types, classes, and more)
  for Rust, TypeScript/JavaScript, Python, and Go files with tree-sitter,
  resolve workspace file dependencies (Rust `use`/`mod`, relative TS imports,
  Python imports, Go package imports), and rank files by PageRank centrality
  over the dependency graph; documented in docs/repo-map.md.

- Debugger-driven agent: DAP client over JSON/stdio with adapter detection
  for LLDB (`lldb-dap`/`lldb-vscode` for Rust/C/C++), debugpy for Python, and
  Node adapters; `debug_launch`, `debug_breakpoint`, `debug_step`,
  `debug_inspect`, and `debug_stop` tools covering launch, set/clear
  breakpoints, continue/next/stepIn/stepOut/pause, stack frames, locals,
  evaluate, watches, and clean session shutdown, with compact variables panels
  in tool cards and `[tools.debug]` adapter/timeout config; documented in
  docs/debugging.md.
- Persistent shell session: the `shell` tool keeps a long-lived bash process
  per run so cwd, exported env, functions, aliases, and history persist
  between calls; timeouts kill and reset the session, explicit `cwd` switches
  and is remembered, stderr is merged into output, and `[tools.shell]
  persistent = false` restores one-shot commands; documented in docs/shell.md.
- Tree-sitter structural search and AST-aware editing: `ast_search` runs
  tree-sitter S-expression queries over Rust, TypeScript/JavaScript, Python,
  and Go files returning capture matches with file, line, column, and text;
  `ast_edit` replaces captured nodes from templates with sibling-capture
  placeholders or renames identifiers across files, with a preview option;
  documented in docs/ast.md.
- Lint and coverage loops: `lint` and `coverage` built-in tools auto-detect
  the project's linter (cargo clippy, eslint, ruff, go vet) and coverage
  runner (cargo llvm-cov, go cover, jest coverage, pytest-cov), parse their
  output into structured issues or line coverage percentages, and support
  command overrides; `[tools.lint] auto_after_edit` appends `[lint]` issues to
  edit results; documented in docs/quality.md.
- Dependency audit: `dependency_audit` built-in tool and `tipple audit`
  (plus chat/TUI `/audit`) run `cargo audit`, `npm audit`, or `pip-audit`, or a
  configured command, and return vulnerabilities sorted by severity with
  advisory id, package, version, fixed versions, and links (`--fix`,
  `--command`, `--json`); `[tools.audit] auto_after_edit` appends `[audit]`
  findings when an edit touches a dependency manifest; documented in
  docs/quality.md.
- Snapshot sandbox: the `snapshot` tool and `tipple snapshot
  list|create|restore|delete` capture the workspace filesystem (skipping VCS
  and build directories) and restore it, removing files created since the
  snapshot; the agent loop automatically snapshots before destructive shell
  commands and notes the snapshot id in the tool result; configurable via
  `[tools.snapshot]` and documented in docs/snapshots.md.
- Crash recovery: interrupted turns are detected from session history
  (trailing user prompt, unresolved tool calls, or tool results with no model
  reply); `tipple run --resume <id>` with no prompt resumes that turn from the
  exact persisted message, orphaned tool calls get an `interrupted` error
  tool result before continuing, and the TUI, chat, and app-server repair
  dangling tool calls before the next turn; documented in docs/commands.md.
- Generic language server client: the `lsp` tool and an auto-detected LSP
  pipeline for TypeScript/JavaScript (`typescript-language-server`), Python
  (`pyright-langserver`, `pyright`, `pylsp`), Go (`gopls`), and Rust
  (`rust-analyzer`) with initialize, didOpen/didChange, publishDiagnostics,
  hover, definition, and document symbols. Diagnostics for edited TypeScript,
  Python, and Go files are appended to the edit result in the agent loop, and
  the existing `rust_lsp` tool now shares the same client; documented in
  docs/lsp.md.
- Multi-provider support (Anthropic, OpenAI-compatible endpoints, Gemini,
  Bedrock, Copilot, and local providers) with retries, streaming, model
  fallback, and context-overflow recovery.
- Agent loop with tool permissions (`allow` / `ask` / `deny`), argument
  scoped rules, custom subprocess tools, MCP servers, subagents, lifecycle
  hooks, compaction, and file checkpoints with undo.
- Markdown-based agents, command templates, and skills, plus `TIPPLE.md`
  context discovery.
- Session store with titles, search, JSON/markdown export, JSON import,
  and pruning.
- Offline demo provider (`--demo` / `TIPPLETREE_DEMO=1`) for API-key-free
  demos and end-to-end tests.
- Self-updater with checksum verification, portable mode, and shell
  completions.
- Repository map: the `repo_map` tool, `tipple map [path] [--limit N] [--symbols N] [--json]`
  CLI, and TUI Map tab extract symbols (functions, types, classes, and more)
  for Rust, TypeScript/JavaScript, Python, and Go files with tree-sitter,
  resolve workspace file dependencies (Rust `use`/`mod`, relative TS imports,
  Python imports, Go package imports), and rank files by PageRank centrality
  over the dependency graph; documented in docs/repo-map.md.
- Hardening check coverage: `scripts/check-core-panics.py` now takes its crate
  list from the workspace manifest instead of a fixed list (covering
  `part/swarm` and any future crate) and stops the production scan only at a
  `mod tests` item, so test-only helpers or literals mentioning `#[cfg(test)]`
  no longer hide production lines below them; documented in
  docs/hardening.md.
- Flake hunt CI workflow: `.github/workflows/flake.yml` reruns the CLI
  library tests and the timing-sensitive pty, platform, surface-extras,
  experience, serve, and approvals suites five times every six hours (and on
  manual dispatch with a `rounds` input), and `scripts/flake-hunt.sh` repeats
  any test command locally, exiting non-zero on the first failing round;
  documented in docs/hardening.md.
- Dashboard server header limits: the web server reads its request line and headers through the bounded line reader, so an unterminated line over 16 KiB closes the connection instead of growing the buffer, and header counts and the 32 MiB body cap stay enforced; documented in docs/hardening.md.
- Debug adapter framing limits: the DAP client reads header lines through the bounded line reader and rejects a `Content-Length` over 16 MiB, matching the LSP client, instead of allocating a buffer of the declared size; documented in docs/hardening.md.
- Updater download limits: `tipple update` streams release assets with a 128 MiB cap and a 120 second request timeout instead of buffering the whole response, and reports an error when either is exceeded; documented in docs/hardening.md.
- Replay fixture drain: `tipple replay` and the replay test helper no longer wait for the event channel to close, which never happened because the loop registers subagent tools that hold a sender clone for as long as the agent lives; queued events are drained instead, so the replay CLI and its tests finish instead of hanging.
- Pending approval order: the approval relay now bumps a new approval's `createdAt` past the latest pending one, so `list_pending()` keeps insertion order even when several approvals arrive inside the same millisecond (previously a flaky HashMap order); covered by `pending_approvals_keep_insertion_order_within_one_millisecond`.
- Archive extraction limits: updater and marketplace `.tar.gz` extraction refuses archives whose inflated size passes 256 MiB instead of unpacking them without a cap; documented in docs/hardening.md.
- tipple multi now drives a workspace manifest: the run targets every manifest repository (or the ones named by --repo <name>), checks out each repository branch (creating it from workspace.base when missing), and opens the pull request against workspace.base; a repository whose branch cannot be checked out is reported and skipped.
- Workspace manifest repo names, paths, roles and branches are trimmed on load, so a padded name like  api  now matches --repo api instead of failing to resolve and slipping past the duplicate-name check.
- The AST file walker (`part/tools/src/ast.rs`) skips symlinks the way the glob, grep and repo walkers already do, so `ast_search` and `ast_edit` no longer read or rewrite files reached through a symlinked directory or file link inside the workspace.
- tipple multi prints a combined per-repository report table (repository, branch, base, commit, run state, pull request, error) and writes it to the state dir as multi/multi-report.md; --json carries the same branch, base, and commit fields per repository.
- `toolchain_bootstrap` runs its installers with a cleared environment plus the scrubbed pairs from `tipple_sandbox::scrubbed_env`, so a remote install script can no longer read provider keys or tokens from the Tippletree process.
- `secret_scan` no longer leaves the workspace: its walker skips symlinks and every supplied path is resolved through `check_path`, so a symlinked directory or an absolute path outside the workspace can no longer be scanned and reported.
- tipple multi exits non-zero when any repository run or pull request failed, instead of reporting success for the whole workspace, and still prints and writes the combined report.
- The safeguard egress check treats a tool URL whose host cannot be parsed (a single-label host like `http://intranet/api`, or a non-dotted IPv4 form) as an unknown host that needs confirmation instead of skipping the check and allowing it.
- `repo_map` now skips symlinked directories and files when it walks the workspace, so a link pointing outside it no longer pulls outside source files and symbols into the map.
- `tipple serve --web` throttles `POST /api/login`: after five failed attempts inside a minute the endpoint answers `429` with `Retry-After` and stops comparing tokens for 30 seconds, and a successful login clears the failure count.
