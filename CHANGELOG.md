# Changelog

## 0.0.1

First release of TippleTree, a terminal coding agent.

### CLI
- Consensus edits: `[second_opinion] consensus = true` gates `write`, `edit`, and `apply_patch` (configurable via `consensus_tools`) on approval from a different reviewer model route before the tool runs, returning the rejection reason to the agent; `block_on_unavailable` controls fail-closed behavior when no reviewer route is reachable.
- Offline mode: `--offline`, `TIPPLETREE_OFFLINE=1`, or `[general] offline = true` refuses network tools (`web_search`, `web_fetch`, issue tracker), disables update checks, and allows only local model providers (`ollama` or a localhost `base_url`); `tipple config set general.offline true` edits the setting.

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
- `tipple commit` with a built-in secret scan: blocks commits when the staged
  diff contains AWS keys, GitHub/Slack/Stripe/OpenAI/Anthropic/Google/npm
  tokens, JWTs, private key blocks, or high-entropy `password`/`token`/`secret`
  assignments, masking every value (inline `tipple:allow-secret` skips a line);
  flags `-m`, `--all`, `--scan-only`, `--allow-secrets`, `--sign`, `--json`;
  chat/TUI `/commit`; `secret_scan` agent tool and secret scanning inside
  `git_commit`; app-server `commit/scan` and `commit/create` with
  `commit/scanned` and `commit/finished` notifications; `[commit]` config
  (`scan_secrets`, `allow_secrets`, `stage_all`, `sign`).
- OS keychain for API keys and config profiles: `tipple auth set` stores keys in libsecret (`secret-tool`) or the macOS Keychain with a `0600` `secrets.toml` fallback, `auth status|remove|migrate` report and manage sources, and plaintext keys move out of `config.toml`; named profiles (`profiles/<name>.toml` overlays) switch per project via `.tippletree/profile`, `--profile`, or `general.profile` with `tipple config profile list|show|create|use|off|set|delete`; TUI, chat, and `tipple serve` hot-reload config edits with validation, keeping the last good config and reporting invalid edits (`config/reloaded` / `config/error`).
- Semantic code search: `semantic_search` tool, `tipple search --semantic <query>` (`--rebuild`, `--json`), and a semantic mode toggle in the TUI search overlay; symbol-aware code chunking, a lazy incremental index under the state directory keyed by canonical repo (gitignored, binary, symlink, and oversized files skipped), optional local embeddings via Ollama/llama.cpp with a deterministic offline token/symbol ranking fallback, and `[semantic_search]` config.
- Role-based model routing (`[roles]`): planner, coder, summariser, and subagent defaults plus per-tool overrides, provider/model/reasoning route selection, ordered fallback chains with short backoff for rate limits/5xx/timeouts/context overflow, non-fallback auth reporting, cost-aware summariser defaults, `tipple models roles`, and role details in `tipple config show`.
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
  friendly missing-auth errors.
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
- Attach to running sessions: `tipple sessions list --live` shows active sessions (pid, host, model, status, attached clients) from a live registry written by servers; `tipple attach <id>` connects over the `tipple serve --web` bridge to stream the transcript and turn events, accept prompts into the same session (last-writer-wins with a transcript note), and `/detach` leaving the session running; app-server adds `session/live`, `session/attach`, `session/detach` and `session/attached`/`session/detached`/`session/writer` notifications.
- Second-opinion review gate (`[second_opinion]`): configurable reviewer route (via model roles/fallback chain), trigger modes (`always`, `diff_threshold`, `commit_or_pr`), structured severity/file/line findings appended to transcripts and emitted as app-server events, TUI/web dialogs for resolving or overriding blocking findings with a logged reason, `tipple run --override-second-opinion`, and manual `tipple review --diff`; unavailable or timed-out reviewer routes degrade to warnings.
- Lifecycle hooks (`[[hooks.entries]]`) for session start, prompt submit, pre/post tool use, permission decisions, and agent stop, with JSON stdin payloads, tool matchers, exit-code pass/block/warn semantics, stdout context injection, timeouts and output caps, and `tipple hooks test <event> [--tool <name>]`.
- File checkpoints: `tipple undo [--list|--all] [--session <id>]`.
- Global `--agent`, `--demo`, and `--theme` flags.
- Subagents: `task`/`parallel_tasks` child runs with parent-linked sessions, final-report-only return, configurable max turns/timeout, nesting depth cutoff, sandbox/permission narrowing, child usage/cost folded into parent totals, streamed TUI cards, `tipple run` stderr status lines, app-server events, `/subagents` in chat, and `tipple run --subagent <agent>`.
- Agent teams: named teammate rosters under `[teams.<name>]` with `[[teams.<name>.members]]` (`name`, `agent` type, `description`, `model`, `max_turns`); the loop registers `team_task` (dispatch to one teammate, which keeps its conversation between calls unless `reset=true`) and `team_parallel` (concurrent members capped by `subagents.max_parallel`), builds the roster into the orchestrator's system prompt, and adds `tipple run --team <name>` plus `tipple team list|show`.
