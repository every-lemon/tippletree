# Changelog

## 0.0.1

First release of TippleTree, a terminal coding agent.

### CLI and commands

- `tipple run` one-shot agent runs with `--model`, `--provider`, `--cwd`, `--max-turns`, `--resume`, `--agent`, `--demo`, and `--json` event output, streaming text, tool activity, and per-run token usage.
- Interactive `tipple` TUI, `tipple chat`/`tipple -i` REPL, and `tipple models`, `tipple auth`, `tipple config`, `tipple doctor`, `tipple update`, `tipple completions`, `tipple themes`, and `tipple keys` commands.
- `tipple init [path] [--global] [--force]` scaffolds project `.tippletree/` directories, `memory.md`, `TIPPLE.md`, and an environment recipe, never overwriting unless forced.
- `tipple docs generate|check|list|site`: generated CLI/tool/slash-command reference, drift and broken-link checks, and a versioned, searchable static docs site.
- `tipple migrate` imports CLAUDE.md, Cursor rules, AGENTS.md, Copilot instructions, and Codex config into `TIPPLE.md` and `config.toml`.
- `tipple explain`, `conventions`, `semver`, `impact`, `map`, `hotspots`, `failure-log`, `failure-triage`, and `code-search` analysis commands.
- `tipple watch` re-runs a failing command and fixes it (`--fix` or agent) until green; `--rerun` watches files and re-runs on change.
- `tipple bisect --test`, `tipple test affected|loop`, `tipple testgen`, `tipple upgrades`, `tipple perf run|sample|list`, `tipple bench run|report|pick`, and `tipple eval suites|run`.
- `tipple container status|run`, `tipple remote status|run|sync|copy`, `tipple dashboard`, `tipple health`, and `tipple long-session` automation surfaces.
- `tipple release` and `tipple changelog` draft version bumps, changelog sections, and GitHub release notes; `tipple man [command...]` writes roff man pages for every subcommand.
- Generic exit-code convention: usage errors exit 2 and handled failures exit 1 across commands, including sessions formats, remote targets, and empty container commands.
- `tipple replay <fixture>` and `tipple notify` for offline fixture replay and terminal notifications.
- `tipple remote run|sync|copy --json` failures emit a single JSON error object (`{"error": "..."}`) on stdout with exit 1 instead of a human stderr line, matching the successful JSON shape.
- Changelog sections group entries by area with a first-release summary in [docs/whats-new.md](docs/whats-new.md).

### Agent loop and tools

- Agent loop with tool permissions (`allow`/`ask`/`deny`), argument-scoped rules, custom subprocess tools, MCP servers, subagents, lifecycle hooks, compaction, and file checkpoints with undo.
- Multi-provider support (Anthropic, OpenAI-compatible, Gemini, Bedrock, Copilot, and local providers) with streaming, retries, model fallback, and context-overflow recovery.
- Built-in agents `general`, `build`, `plan`, `explore`, `debug`, `review`, `test`, `docs`, `refactor`, `git`, `security`, `explain`, `perf`, and `migrate`, plus user-defined agents and custom slash commands.
- `testgen` mode and `tipple testgen` coverage-guided test writing; `task`/`parallel_tasks` subagents; agent `[[teams.<name>]]` rosters; and swarm task board and merge queue.
- Shell tool with persistent bash sessions, tree-sitter `ast_search`/`ast_edit`, `grep`/`glob`, `patch` previews and atomic multi-file application, and `snapshot` rollback.
- Development tools: `lsp` (hover, definition, symbols, references, rename, code actions), `notebook` execution, persistent `python`/`node`/`ruby` kernels, DAP debugger tools, and `browser` automation over the DevTools protocol.
- Analysis tools: `repo_map`, `hotspots`, `test_impact`, `impact`, `code_search`, `semantic_search`, and tree-sitter symbol indexing.
- Package, test, and build tools: `test_run`, `package_projects`/`package_add`/`package_remove`, `lint`, `coverage`, `dependency_audit`, `fix_build`, `runtime_detect`, `toolchain_bootstrap`, and `sql`/`csv` data tools.
- `http_request` client with JSON/form/text bodies, timeout and redirect controls, secret-referenced auth, redaction, saved requests with placeholders, and a local `tipple http mock`/`tipple mock serve` server.
- Git and issue tooling: git branch/PR/rebase/merge/worktree/reset tools, issue-tracker tools for GitHub and Linear, auto-PR with generated narratives, `tipple pr review`, `tipple ci watch`, and commit secret scanning.
- Tool argument validation against every tool's JSON schema before permissions resolve, and tool output compression/spooling for oversized results.
- Project guidance via `TIPPLE.md`, `.tippletree/review.md` checklists, environment recipes, and memory entries.
- Context compaction v2 (budget-aware, pinned facts, `/compact preview`), handoff notes on turn-cap or fallback, interrupted-turn repair, and crash-safe session rewrites.

### Safety, policy, and secrets

- TippleTree Safeguard blocks offensive-security work at the prompt and every tool call, with normalization, named-rule explanations, `[safeguard]` config, audit log, and `tipple safeguard status|check|log`.
- Safeguard network egress checks every shell command, background job, and URL fetch against `[safeguard.egress]`, with allow/deny hosts, secret patterns, payload thresholds, and confirmation prompts.
- Safe mode (`--safe`, `TIPPLE_SAFE_MODE=1`, `[safe_mode]`, or `.tippletree/safe-mode`) denies network commands and package installs and confines writes to the workspace; subagents inherit it.
- Policy layers merge org, project, and user policy with precedence, rule action mapping for git tools, symlink resolution, `tipple policy layers|diff|check`, and policy presets (`strict`, `balanced`, `yolo`).
- Shell allowlist mode with wrapper-program inspection, redirection rejection, env-assignment handling, and dry-run explanations.
- Secret manager lookups (1Password `op://` and Bitwarden `bw:`), OS keychain support for API keys, `tipple auth set|status|remove|migrate`, and secret scanning in commits and `secret_scan`.
- Secret health: log scrubbing, crash-report redaction, hash-chained tool-call audit log with redaction, and redacted `tipple bug bundle` output.
- Approval forwarding to a phone (`/approve` links, ntfy/webhook `[approval_push]`), batched and queued approvals, and `tipple approvals` telemetry for repeated allow/deny decisions.
- Web URL policy: private-host blocking, WHATWG IPv4 host normalization, redirect re-checks on every hop, and credential-safe redirect guards that compare origins.
- Safeguard egress checks treat a tool URL whose host cannot be parsed (a single-label host like `http://intranet/api`, or a non-dotted IPv4 form) as an unknown host that needs confirmation instead of skipping the check.

### Sessions, exports, and replay

- Session store with titles, search (BM25 inverted index), JSON/markdown/HTML/cast/PDF/OpenAI/Anthropic export and import, and pruning.
- Session forks, comparison, diffing, tags, pinning, folders, transcript bookmarks, and live session listing/attach over `tipple serve --web`.
- Session schema version 2 with atomic migration on open and crash-safe appends/rewrites; `tipple sessions compact` rewrites superseded records losslessly.
- Self-contained HTML transcripts, asciinema v2 `.cast` replay with event timestamps, and PDF export with no external tools.
- Session search index with incremental refresh and `tipple sessions reindex`; `tipple doctor` reports index health.

### Sync, workspaces, and multi-repo

- Git-remote settings and session sync (`tipple sync`, `pull`, `push`, `status`, `remote`) with redacted config, conflict copies, and per-file hashes.
- Sync hub (`tipple sync serve|connect|upload|download|records|conflicts`) with constant-time bearer auth, versioned records, `409` conflicts, and `[sync_server]` config.
- Hub-backed config, sessions, project memory, and org policy sync; atomic downloads and conflict-copy handling.
- Team workspaces (`tipple workspace init|status|share|sessions|memory|permissions|members|apply`) with `owner`/`editor`/`viewer` roles enforced in CLI and app-server write routes.
- Multi-repo orchestration (`tipple multi`) driven by `.tippletree/repos.toml` and `[multi_repo]`, with per-repository branch checkout, linked PR bodies, and a combined report.
- Browser, phone approval, and app-server bridges over the same JSON-RPC server; `tipple serve --web` Web UI with live SSE transcripts, permissions, and session management.

### Configuration, providers, and local models

- `config.toml` schema versioning with `tipple config migrate`, `config validate`, `config show` (redacted), and `config set` for scalar keys.
- Config profiles (`tipple config profile list|show|create|use|off|set|delete`), hot reload for TUI/chat/server, and per-project `.tippletree/profile`.
- `[general]` themes, update channels (`stable`/`beta`/`nightly`), offline mode, fallback models, editor choice, update checks, and `[budget]` warnings and caps.
- Role-based routing (`[roles]` and `[routing]`) with model/provider/reasoning chains, fallbacks, and `tipple models roles|routes`.
- Local model support for `ollama` and `llamacpp` (`[local]`), `tipple local status|launch|use`.
- Remote execution backends (`[remote]`: local, docker, devcontainer, ssh), SSH profiles, `rsync` sync, `scp` copy, and container environments via `.tippletree/environment.toml`.
- Custom tools (`tools/*.toml`), `[tools.custom]`, plugin and skill installation with pinned commits, marketplace index search/verify/install/update/validate/pack, WASM plugin tools, and signed indexes.
- MCP stdio/HTTP servers with namespaced tools, scrubbed environments, and `tipple mcp list|add|remove|test|catalog|install`.

### Dashboard, web, and integrations

- `tipple dashboard` multi-workspace view with session activity, spend, hotspots, recent sessions, JSON, and self-contained HTML; `tipple health` repository reports.
- `tipple dashboard serve` read-only web dashboard on loopback with token/cookie auth, loopback Host/Origin checks, role-aware actions, `/api/whoami`, and an editor Export action.
- Web UI at `/ui` for sessions, live tool calls, approvals, review-mode hunks, diff view, jobs, and usage status.
- App-server JSON-RPC methods for sessions, diffs, PRs, CI watch, issues, commits, jobs, models, signing, protection, review, and safeguard events.
- Issue-to-PR flow (`tipple ship`), PR narrative generation, multi-bot review (`tipple review --bots`), and second-opinion gates.
- Long Session mode with bounded turns, budgets, check-ins, logs, reports, and resumable state.

### TUI and terminal

- Streaming transcript with markdown, syntax-highlighted code, collapsible reasoning, tool cards, sticky-tail scrolling, and long-line wrapping inside transcript width.
- Composer with line editing, history, bracketed paste, slash command palette, and `@` file mentions; palette Enter runs the highlighted command under a partial filter.
- Multi-session tabs, workspace switcher, side panels (Files, Diff, Todo, Usage, Git, Sessions, Jobs, Map), settings overlay, theme editor, and inline PNG previews.
- Keybinding presets (`vim`, `emacs`, `chrome`), remappable keys, `/memory`, `/usage`, `/explain`, visual copy mode, transcript find, and `/sessions` picker.
- Notifications and sound: OSC 777 notices and bells on long-turn completion or approval requests while unfocused, `tipple notify`, and `TIPPLETREE_NOTIFY_COMMAND`.
- Interface i18n for English, Spanish, German, and French; `/screen-reader` mode; `NO_COLOR` rendering.
- TUI fixes: the settings shortcut stays inert under the model picker, session picker, and slash-command palette; approval queue ordering, stale error toasts, model-picker clamping, session-picker truncation, composer history draft restore, cursor display columns, and search-result clamping.

### Documentation, release, and CI

- Every guide under `docs/` linked from the README index, with `tipple docs check` keeping commands, reference docs, and links in sync.
- `docs/whats-new.md` summarizes the first beta release for release notes.
- Release workflow builds Linux (x86_64/aarch64), macOS (aarch64/x86_64), and Windows x86_64 archives with checksums and `SHA256SUMS`; `install.sh` verifies and installs them.
- Self-updater with staged `--apply-update`/`--verify-update`, checksum verification, atomic swap, rollback on failed child, Windows replacement path, and 128 MiB download cap.
- CI: fmt, clippy, tests, docs reference drift, core panic hardening, release/install/checksum fixtures, compatibility matrix, docs site artifact, informative performance budgets, and scheduled flake-hunt/soak workflows.
- Hardening and bounds: bounded web request headers, DAP framing, archive extraction, crash log tails, tool output spool, and explicit allowlist for `scripts/check-core-panics.py` crates.
- Performance baseline runner with checked-in `perf/budgets.json`, `tipple perf sample` perf/timing wrappers, and faster prompt-injection scanning.
- Changelog and release note workflow (`tipple changelog`, `tipple release --apply`) with semver-aware updater comparisons.
