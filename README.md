<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/tipple-mono.svg">
    <img src="assets/brand/tipple-logo.svg" alt="Tipple" width="420">
  </picture>
</p>

# TippleTree

TippleTree is a single-binary coding agent for the terminal, written in pure
Rust for Linux, macOS, and Windows. One binary — `tipple`, also installed as
`tt` —
carries the provider layer, agent loop, tool registry, session store,
configuration, interactive TUI, one-shot CLI, and in-place self-updater.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/TippleTree/tippleagent/main/scripts/install.sh | sh
```

The installer picks the release archive for the machine it runs on, verifies
it against the published SHA256 file, installs `tipple` into `~/.local/bin`
(use `--prefix DIR` to change that), and links `tt` beside it. `--version
vX.Y.Z` pins a release, and every release also carries a combined
`SHA256SUMS` signed with Sigstore (`SHA256SUMS.sigstore`).

| Platform | Release assets |
| --- | --- |
| Linux x86_64 | `tipple-linux-x86_64.tar.gz` |
| Linux aarch64 | `tipple-linux-aarch64.tar.gz` |
| Linux x86_64, musl libc (Alpine) | `tipple-linux-x86_64-musl.tar.gz` |
| macOS Intel and Apple silicon | `tipple-macos-universal.tar.gz` |
| Windows x86_64 | `tipple-windows-x86_64.zip`, `tipple-windows-x86_64-setup.exe` |
| Windows aarch64 | `tipple-windows-aarch64.zip` |
| Debian, Ubuntu | `tipple_<version>_amd64.deb`, `tipple_<version>_arm64.deb` |
| Fedora, RHEL, openSUSE | `tipple-<version>.x86_64.rpm`, `tipple-<version>.aarch64.rpm` |

Every archive carries the man pages, shell completions, and docs beside the
binary; see [docs/install.md](docs/install.md) for manual install, package
install, portable mode, and update details.

## Quick start

```sh
tipple auth set anthropic <key>   # store a provider key in the OS keychain (secure file fallback)
tipple models                     # browse the model catalog
tipple run "explain this repo"    # one-shot agent run, streams to stdout
tipple chat                       # line-based interactive chat (also tipple -i)
tipple                            # interactive TUI
tipple run --demo "show me"       # offline demo, no API key needed (TIPPLETREE_DEMO=1)
```

On first launch with no provider key, the TUI opens an onboarding wizard:
pick a provider, paste the API key (masked), choose a default model and an
update channel (`stable`, `beta`, or `nightly`), and it writes `config.toml`
for you.

## Commands

| Command | What it does |
| --- | --- |
| `tipple init [path] [--global] [--force]` | Scaffold `.tippletree/` (agents, commands, skills, memory, env) and `TIPPLE.md`, or global config files |
| `tipple env list\|show <name>\|run <name> [--dry-run]` | List, show, or run environment recipes from `.tippletree/env.md`; recipes are also listed in the agent system prompt |
| `tipple db list\|introspect\|query\|migrate` | Database clients for SQLite and PostgreSQL: redacted connection list, tables/columns/indexes introspection, read-only query runner with row limits, and migration drafting with `--apply`; connections live under `[databases.<name>]` |
| `tipple telemetry [summary [--json]\|clear]` | Show or clear local-only telemetry events under the state dir |
| `tipple bug bundle [--out <path>]` | Write a redacted diagnostic archive (doctor report, redacted config, telemetry summary, newest log tail) |
| `tipple migrate [--global] [--apply] [--force] [--json]` | Import `CLAUDE.md`, `.cursorrules`, `.cursor/rules/*.mdc`, `AGENTS.md`, Copilot instructions, and Codex config into `TIPPLE.md` and `config.toml` (dry run unless `--apply`) |
| `tipple conventions [--apply] [--json]` | Discover build/test/lint/format commands, config files, CI, and commit style, and write a reviewable conventions block into `TIPPLE.md` |
| `tipple [--theme <name>] [--cwd <path>]` | Launch the interactive TUI (alternate screen, mouse, themes); `--theme` or `TIPPLE_TREE_THEME` picks `dark`, `light`, `high-contrast`, `forest`, `sunset`, or a custom theme, and `--cwd` starts in a workspace |
| `tipple run [prompt]` | One-shot agent run; flags `--model`, `--provider`, `--cwd`, `--max-turns`, `--subagent <agent>`, `--team <team>`, `--image <path>` (repeatable), `--resume <session>`, `--agent <name>`, `--demo`, `--json`, `--override-second-opinion <reason>` |
| `tipple run --resume <id>` (no prompt) | Crash recovery: resume an interrupted turn from its last persisted message, repairing orphaned tool calls |
| `tipple review --diff [--override-reason <reason>]` | Run the second-opinion review gate manually on the working-tree diff |
| `tipple review --bots [--bot <name>] [--json] [--pr <number>]` | Multi-bot review fan-out over the working-tree diff: built-in correctness, security, tests, performance, and docs reviewers (`[review_bots]` config), findings deduplicated and ranked by severity with file:line anchors, `--pr` posts inline PR comments |
| `tipple fix-last [--dry-run] [--run] [--json]` | Explain the last failed shell command (from the shell tool `last-error.json` record or the `tipple shell-hook` terminal hook) and propose a corrected command |
| `tipple record-last --exit-code <n> [--output <text>] [--cwd <path>] -- <command>` | Record a failed command (and its output) so `tipple fix-last` can explain it; `tipple shell-hook <bash\|zsh\|fish>` prints the shell hook that calls it after a non-zero exit |
| `tipple approvals [--threshold N] [--apply] [--json] [--clear]` | Approval telemetry: summarize noted allow/deny decisions and suggest `[tools.rules]` policy rules for what you always approve |
| `tipple checklist [--json] [path]` | Show the per-repo review checklist from `.tipple/review.md`, which is added to the agent system prompt and checked by the second-opinion reviewer |
| `tipple explain [path] [--json] [--ask <question>]` | Repository onboarding overview: languages, top directories, manifests with build/test commands, entry points, tests, docs, CI, and project guidance; `--ask` answers a question with the read-only `explore` agent grounded in the overview |
| `tipple testgen [--top <n>] [--target <pct>] [--dry-run] [--no-verify]` | Coverage-guided test generation: rank the least-covered source files with their uncovered line ranges, run the `testgen` agent to write tests, and report the coverage delta |
| `tipple test affected [--base <ref>] [--dry-run] [--json]` | Run only the tests that cover changed files, mapping changed paths to cargo packages/test targets and module test files and falling back to the full suite when no target matches |
| `tipple test loop [--target <pct>] [--max-iterations <n>] [--file <path>] [--no-agent] [--json]` | Coverage-guided fix loop: report uncovered line ranges in the files just edited, run the `testgen` agent to close them, and stop on target reached, failing tests, no progress, or the iteration limit |
| `tipple test watch [--max-runs <n>] [--poll-ms <ms>] [--debounce-ms <ms>] [--timeout-secs <s>]` | Watch the workspace and rerun only the tests that were failing, narrowing to the failing names through the runner's own filter and falling back to the full suite after a green run |
| `tipple run --long` / `tipple sessions long <id>` | Bounded autonomous long sessions with start/min/max timing, budgets, tick cadence, stop reasons, persistent log/report, and resumable state |
| `tipple chat` (`tipple -i`) | Line-based interactive chat: streaming output, multiline input, slash commands (`/model`, `/agent`, `/compact`, `/sessions`, `/resume`, `/new`, `/help`, `/quit`), persisted sessions, `--resume <id>` |
| `tipple serve [--model <name>] [--provider <p>] [--agent <name>]` | Headless JSON-RPC 2.0 app-server on stdin/stdout for editor integrations; honours `--cwd` and `--demo`, streams turn notifications, relays permission requests, and exits cleanly when stdin closes |
| `tipple serve --web [--host <addr>] [--port <port>] [--token <token>]` | Serve the embedded, token-authenticated browser UI from the same app-server over HTTP/SSE (`/ui`); defaults to `127.0.0.1:8787` |
| Approval forwarding to a phone | `[approval_push]` pushes each `permission/request` to an ntfy topic or JSON webhook with a mobile `/approve` link; Approve once / Always allow / Deny on the phone answers the same approval gate, with `--timeout_secs` auto-deny and `approval/pending`, `approval/pushed`, `approval/resolved` events |
| `tipple git <args>` | Run git commands in the workspace with the `git` args passed through |
| `tipple sync [run\|status\|pull\|push\|remote <url>]` | Sync settings and sessions across machines through a git remote (`--json` for the summary) |
| `tipple workspace init\|status\|share\|sessions\|memory\|permissions\|members\|apply` | Team workspace folder for shared sessions, memory, tool permissions, and members (`[workspace] path`) |
| `tipple multi "<prompt>" [--repo <path>]... [--no-pr] [--json] [--list] [--manifest <file>]` | Run one prompt across several repositories and open pull requests linked to one another, or list the repositories from a `.tippletree/repos.toml` workspace manifest |
| `tipple tools [list [--json]\|validate [file]\|new <name>]` | List, validate, or scaffold TOML-defined custom tools from tool files and `[tools.custom]` |
| `tipple models [provider \| roles \| routes]` | List the provider catalog and configured default, show the model role table and fallbacks, or explain resolved routing policy tiers with reasons |
| `tipple provider status [provider]` | Probe each configured provider for reachability and latency, report its model list and remaining rate-limit quota when the provider sends it (`--json`, `--timeout-ms`) |
| `tipple bench run\|report\|pick` | Score several `provider/model` routes on an eval suite from your repo, rank them by pass rate, cost, and speed, and write the winner into `[roles]` for a role |
| `tipple local status\|launch\|use` | Local model support for Ollama and llama.cpp servers: probe the endpoint, list models, start `llama-server` with `[local]` GPU offload flags (`gpu_layers`, `ctx_size`, `threads`, `flash_attn`), and point the default provider at the local model |
| `tipple mcp list\|add\|remove\|test\|catalog\|install` | Manage MCP servers and test stdio/HTTP connections; `catalog` browses well-known servers and `install` adds one (with `--env KEY=VALUE` for its tokens); tools register as `mcp__<server>__<tool>` under normal permissions |
| `tipple auth set <provider> [key]` | Store a provider API key in the OS keychain or secure fallback file (prompts on a TTY); `[secrets] refs` can also resolve keys from 1Password or Bitwarden |
| `tipple auth status` / `remove <provider>` / `migrate` | Show key sources, delete a stored key, or move plaintext config keys into the secret store |
| `tipple sessions [--search <q>]` | List saved sessions, or ranked full-text search over a local session index (`tipple sessions search <query>`, `--cwd`, `--model`, `--since <days>`, `--limit`, `--json`); `tipple sessions reindex` rebuilds it |
| `tipple pr create` | Commit, push, and open a PR with a generated body on a fresh branch (`--title`, `--body`, `--branch`, `--base`, `--draft`, `--label`, `--issue`, `--verify`, `--json`); prints exact push/PR commands when `gh` is missing or unauthenticated; also `tipple run --pr`, TUI/chat `/pr`, app-server `pr/create` |
| `tipple pr narrative` | Generate a PR narrative from the branch diff and linked issue: commits, files grouped by area with line counts, verification steps inferred per changed crate, risk notes (workflow, config, security, dependencies, broad changes), and `Fixes`/`Closes` linking from `--issue` or branch codes (`--base`, `--title`, `--verify`, `--out`, `--json`); also chat `/pr narrative` and app-server `pr/narrative`; used as the default body for `tipple pr create` |
| `tipple pr review <number>` | PR review assistant: groups review/issue comments by file and line, skips bots and resolved threads, lists them as a dry run, and with `--apply` applies GitHub suggestion blocks, commits, pushes, replies in-thread, resolves threads, and re-requests review; also `/pr review <n>` in chat/TUI and app-server `pr/review` with progress notifications |
| `tipple ci watch <number>` | Watch a PR's CI checks, report state changes, map failures to files/tests, and attempt fixes on the branch with a hard attempt cap (`--once`, `--no-fix`, `--interval`, `--max-attempts`, `--json`); says so plainly when the repo has no workflows; also chat/TUI `/ci watch <n>` (TUI status bar indicator) and app-server `ci/watch` with `ci/status`, `ci/failure`, `ci/fix`, `ci/result` notifications |
| `/commit-style [write]` (chat/TUI) | Learn the repo's commit message style from history (prefixes like `Added for`, conventional commits, subject length, trailers) and suggest a subject for changed files; `write` stores `commit subject:` in `TIPPLE.md`; app-server `commit/style` takes `limit` and `paths` and returns the style plus a suggestion |
| `tipple issue list\|show\|create\|comment\|close\|label\|assign\|triage` | GitHub Issues (authenticated `gh` or REST token) and Linear (GraphQL API key) tracking: list/search, read with comments, create, comment, label, assign, close, and triage (rule-based labels, duplicate detection, least-loaded assignment, and a proposed plan, dry run unless `--apply`); also agent tools (`issue_list`, `issue_show`, `issue_create`, `issue_comment`, `issue_close`, `issue_label`, `issue_assign`, `issue_triage`), chat/TUI `/issue <n>`, and app-server `issue/*` with `issue/*` notifications |
| `tipple ship [<issue>\|--pick]` | Issue-to-PR pipeline: reads the issue, plans it with the agent, implements it, runs `--test-command`, and opens a PR that closes the issue (`--label`, `--plan-only`, `--no-plan`, `--draft`, `--no-pr`, `--provider`, `--model`, `--max-turns`, `--json`); `[issue_pr]` config for `plan`, `test_command`, `draft`, `labels`, `branch_prefix` |
| `tipple commit` | Secret scan plus commit: scans staged changes for keys, tokens, private keys, and high-entropy credentials and blocks on matches (`-m <message>`, `--all`, `--scan-only`, `--allow-secrets`, `--sign`, `--json`); also chat/TUI `/commit`, agent tools `secret_scan` and `git_commit`, and app-server `commit/scan`, `commit/create` |
| `tipple signing [status]` / `tipple signing setup [--format ssh\|gpg]` | Show or configure commit signing: reports format, key, `commit.gpgsign`, tool availability and allowed signers; `setup` creates an SSH signing key with an allowed-signers file (`--format ssh`) or wires a GPG key id (`--format gpg --key <id>`); also chat `/signing` and app-server `signing/status` |
| `tipple protect [branch]` | Check GitHub branch protection for a branch: required status checks, required reviews, admin enforcement, force-push and deletion rules (`--repo`, `--json`); `tipple pr create` reports the base branch protection as a note; also chat `/protect` and app-server `protection/check` |
| `tipple sessions export\|import\|prune` | Export a session (`--format json\|md\|html\|cast\|pdf\|openai\|anthropic`, `-o file`; `cast` is an asciinema v2 replay, PDF needs `-o`), import a JSON export or OpenAI/Anthropic message files (`--format auto\|openai\|anthropic`), or prune sessions older than `--older-than <days>` |
| `tipple sessions diff <left> <right>` | Compare two sessions step by step (text, tool calls, tool results) with `changed`/`removed`/`added` entries, per-side token/cost headers, `--only-changes`, `--ignore-whitespace`, `--include-thinking`, `--max-chars`, `--json`, `-o file`; also app-server `session/diff` |
| `tipple replay <fixture>` | Replay a recorded session fixture offline: recorded provider responses and tool results are served in order for a byte-identical transcript, with `--prompt` to override the stored prompt and `--json` for `{ text, transcript, events }` |
| `tipple conflicts list\|show\|resolve` | Inspect merge conflicts in the working tree and resolve a file with `--choose ours\|theirs\|union`, printing each choice, plus `--dry-run` and `--verify` to compile the affected crate |
| `tipple artifacts` | Write brand-styled repo artifacts into one directory: an SVG architecture diagram plus mermaid source, a repository report, a changelog section, PDF exports of both, and an index page carrying the theme tokens (`--out`, `--from`, `--version`, `--json`) |
| `tipple semver` | Public API diff between two git refs: breaking (removed or resignatured items), additive (new items) and internal changes per workspace crate, with a suggested version bump (major/minor/patch, 0.x aware) and a changelog-ready summary (`--base`, `--head`, `--json`) |
| `tipple release` | Release assistant: reads the manifest version, computes the next version (`--bump patch\|minor\|major`, `--version`), drafts the changelog section and release notes with a compare link, and with `--apply` bumps the version, updates the changelog, commits, and tags (`--date`, `--from`, `--repo-url`, `--notes-file`, `--no-commit`, `--no-tag`, `--no-changelog`, `--allow-dirty`, `--json`) |
| `tipple changelog` | Generate a changelog section from git commits: classifies subjects into Added/Changed/Fixed/Removed, links PR numbers, defaults the range to the latest tag..HEAD (`--from`, `--to`, `--version`, `--date`, `--include-merges`, `--repo-url`, `--write`, `--output`, `--json`), and prepends or replaces the `## Unreleased` section in `CHANGELOG.md` |
| `tipple sessions list --live` / `tipple attach <id>` | List sessions hosted by running servers and attach to one from another terminal over the web bridge (live transcript/events, prompts into the same session, `/detach` leaves it running) |
| `tipple preview [list\|start\|stop\|output]` | Live preview: start a dev server as a background job, detect or take its port, wait until it listens, and print the URL (`--port`, `--name`, `--cwd`, `--timeout`); `list`, `stop <id>`, and `output <id>` manage it; also the `preview` agent tool and `[tools.preview]` config |
| `tipple usage [--days N] [--json]` | Show spend totals by day, model, and provider from the usage ledger |
| `tipple dashboard serve [--port 8788] [--token <token>] [--days 30] [--print-url]` | Serve the local-only, read-only web dashboard on `127.0.0.1` with sessions, cost analytics, repo health, active tasks, and recent activity; tokenised URL plus Host/Origin checks, self-contained HTML/JS embedded in the binary |
| `tipple dashboard [path...]` | Multi-workspace dashboard: each repository's health side by side with session activity (sessions, messages, spend, tokens, last active), hotspots, and recent sessions (`--days`, `--limit`, `--session-limit`, `--no-issues`, `--json`, `--html`) |
| `tipple health [path...]` | Repository health dashboard: test files/cases, coverage, dependency count and lockfile age, open issues, and git churn hotspots (`--days`, `--limit`, `--no-issues`, `--json`, `--html` for a self-contained dashboard across several repos); also the `repo_health` agent tool |
| `tipple stats [--days N] [--json]` | Cost analytics from the usage ledger: spend, tokens, sessions, averages, peak day, daily series, and model/provider shares |
| `tipple upgrades` | Propose dependency upgrades (cargo, npm, pip, go) grouped into safe and risky with changelog and advisory summaries, and apply them while running project tests (`--json`, `--apply`, `--all`, `--package`, `--timeout`) |
| `tipple audit` | Audit dependencies for known vulnerabilities (`cargo audit`, `npm audit`, `pip-audit`, or a configured command), sorted by severity with fixed versions and advisory links (`--fix`, `--command`, `--json`); also the `dependency_audit` agent tool, chat/TUI `/audit`, and `[tools.audit]` config |
| `tipple worklog [start\|stop\|add\|list\|summary\|status]` | Track time per session and task with a start/stop timer or manual entries, list entries with filters, and summarise totals by task and session |
| `tipple memory [add "<text>" [--project]] [remove <index-or-text>]` | List, add, or remove persistent global/project memory entries |
| `tipple knowledge [add \"<text>\" [--tag t] [--source s]] [search \"<query>\"] [remove <id-or-text>] [ingest [--path dir]]` | Durable project knowledge entries plus search and doc ingestion (`knowledge` agent tool, `--json` output) |
| `tipple config [show\|validate\|migrate\|set <key> <value>\|profile ...]` | Print config path/defaults, show redacted TOML, validate values, migrate/back up config, set a scalar key, or manage named profiles per project |
| `tipple search <query>` | Search code semantically over a lazy local chunk index with offline token ranking or local Ollama/llama.cpp embeddings (`--rebuild`, `--json`) |
| `tipple doctor` | Diagnose config, providers, state dir, sandbox, update reachability, terminal |
| `tipple remote status\|run\|sync\|copy` | Execute shell commands in Docker, a devcontainer, or over SSH (named `remote.ssh_profiles` host profiles), sync the workspace with rsync, or copy files with `scp` (`--json` output) |
| `tipple container status\|run` | Start a per-task container from the checked-in `.tippletree/environment.toml` (image, Dockerfile, existing container, or docker compose service), run the command inside it, and remove it on exit |
| `[review]` mode | Hunk-by-hunk approve / reject / edit of pending file changes in the TUI and `tipple chat` |
| `tipple hooks list` | Show configured lifecycle hooks (event, matcher, timeout, command) |
| `tipple hooks test <event> [--tool <name>]` | Run matching hooks against a sample payload and print results |
| `tipple undo [--list|--all] [--session <id>]` | List or revert file checkpoints from write/edit tools |
| `tipple bisect --test <cmd>` | Auto-bisect git history in throwaway worktrees to find the breaking commit, with culprit diff and revert hint |
| `tipple rewind [--list] [--turn <n>] [--no-files] [--session <id>]` | List session turns or rewind the workspace and transcript to the end of an earlier turn |
| `tipple revert [--list] [--message <n>] [--no-files] [--session <id>]` | List session messages or revert the transcript and the files touched after that message back to that point |
| `tipple policy check <read\|write\|exec> <target>` | Dry-run the `[[policy.rules]]` allow/deny globs for a path or command and print the decision and matched rule |
| `[policy] shell_allowlist_mode` + `shell_allowlist` | Allow configured shell command prefixes or glob patterns to run without asking while everything else asks; denies still win and `tipple policy check exec` shows the matched entry |
| `tipple undo-tree list\|diff\|restore\|capture` | Per-turn workspace snapshots: list turns, diff a turn or one file, and restore one file or the whole tree to an earlier turn with a conflict report instead of a silent overwrite |
| `tipple snapshot list\|create\|restore\|delete` | Snapshot the workspace tree and roll back risky shell commands; the loop snapshots automatically before destructive shell commands |
| `tipple skills [list\|show <name>\|add <git-url>\|remove <name>\|update [name]]` | List, show, install, update, or remove skills; installs pin the fetched commit in the config skills directory |
| `tipple plugins list\|add\|remove\|enable\|disable` | Manage `.tipple-plugin.toml` plugins that contribute skills dirs, hook entry points, and sandboxed WASM `[[tools]]` |
| `tipple eval suites` / `tipple eval run <suite>` | Run prompt/eval regression suites (built-in `core`, `prompts`, or project `.tippletree/evals/*.toml`) in isolated workspaces with file, output, and command checks |
| `tipple jobs list\|show <id>\|attach <id>\|kill <id>\|watch` | Manage background shell jobs that outlive a turn (registry in the state dir, output tailing, follow, kill, completion watch with notifications) |
| `tipple safeguard status\|check\|log\|egress check` | Inspect the built-in Safeguard policy, classify a command or prompt, check outbound network egress, and read the audit log |
| `tipple audit-log [--tail N] [--tool <name>] [--json]` | Read the tool-call audit log (decisions `allow`/`ask`/`deny`, session, arguments, denial reason) written by `[audit]` |
| `tipple crash-report [--path|--list] [--limit N] [--json]` | Show the newest crash report written on panic, print only its path, or list recent reports (`--json` for structured output) |
| `tipple team list\|show <name>` | List configured `[teams.<name>]` rosters and members, or show one team's members, agent types, models, and turn budgets |
| `tipple swarm board\|add\|claim\|done\|release\|next\|queue\|push\|merge\|cancel` | Shared task board and FIFO merge queue for parallel agents; `merge` lands queued branches in order and records conflicts |
| `tipple watch [--max-attempts N] [--timeout-secs S] [--fix <cmd>] [--no-agent] [--rerun] <command>` | Re-run a failing command, hand the failure tail to the agent or `--fix`, and repeat until it passes; `--rerun` reruns the command when workspace files change |
| `tipple agent list\|show <name>` | List built-in premade agents (`general`, `build`, `plan`, `explore`, `debug`, `review`, `test`, `docs`, `refactor`, `git`, `security`, `explain`, `perf`, `migrate`) and user-defined agents (config/project `agents/*.md`), or show one agent's metadata, tools, permissions, and prompt |
| `tipple impact [files...] [--json]` | Map changed files to the tests likely to be affected via test naming conventions and the dependency graph (also the `test_impact` tool) |
| `tipple hotspots [path] [--days N] [--limit N] [--json]` | Rank source files by churn times cyclomatic complexity from git history (also the `hotspots` tool) |
| `tipple failure-log [file\|-] [--context N] [--top N] [--json]` | Parse a stack trace or CI log, resolve Rust/Python/JS/Go frames to source, rank the likely culprit, show surrounding code and the last commit that touched it |
| `tipple snippets list\|show <name>` | List built-in and user-defined prompt snippets (`$ARGUMENTS` expansion, project snippets under `.tippletree/snippets/`) or show one snippet's prompt and source |
| `tipple http list\|show\|run <name> [--param k=v]` | List, show, or send saved HTTP requests from `.tippletree/http-requests/*.toml` with `{{param}}` substitution (the `http_request` tool runs them by name too); `tipple http mock <routes.toml>` serves canned responses for offline runs |
| `tipple mock check\|serve [routes.toml]` | Validate a mock route table or serve canned HTTP responses on `--host`/`--port` until interrupted |
| `tipple keys list\|set <action> <chord>\|preset [name]` | List TUI keybinding actions with chords, remap one action in config, or apply a `vim`, `emacs`, `chrome`, or `default` preset |
| `tipple themes list` | List built-in and custom themes (`dark`, `light`, `high-contrast`, `forest`, `sunset`, or a custom theme) |
| `tipple perf run\|sample\|list` | Time hot-path workloads in ns/iter with saved baselines and regression thresholds, profile the hottest functions, or list stored baselines |
| `tipple code-search [query...] [--rebuild] [--limit N] [--json]` | Search the tree-sitter symbol and content index for a workspace, rebuilding it on demand |
| `tipple codemod list\|run <recipe> [--apply]` | List built-in tree-sitter migration recipes or run one, printing a diff unless `--apply` is passed |
| `tipple docs check\|generate\|list\|site` | Generate or check the reference docs for drift and broken links, list generated docs, or build a static HTML docs site |
| `tipple notify <message>` | Send a desktop terminal notification with an optional bell |
| `tipple update [--check]` | Check GitHub Releases, download with SHA256SUMS verification, stage, atomically apply, and verify health (restores backup on failure) |
| `tipple completions <shell>` | Generate bash/zsh/fish completions |
| `tipple man [command...] [--dir <path>] [--list]` | Print or install roff man pages for `tipple` and every subcommand |
| `tipple --version` | Print `tipple 0.0.1` |
| `tipple map [path] [--limit N] [--symbols N] [--json]` | Rank workspace source files by dependency centrality and print each file's symbols and dependencies (also the `repo_map` tool and the TUI Map panel tab) |

### Screenshots

![TippleTree welcome screen](docs/screenshots/welcome.png)

![TippleTree transcript with a tool call, composer, and slash command palette](docs/screenshots/transcript.png)

The captures are golden renders of the TUI through the offscreen test backend in
`part/tui/tests/snapshot_render.rs`; refresh them with
`scripts/render-ansi-png.py docs/screenshots/welcome.ansi docs/screenshots/welcome.png`.

### TUI highlights

- Streaming transcript with markdown, syntax-highlighted code blocks,
  collapsible reasoning and subagent transcripts, tool cards with status,
  and sticky-tail scrolling (`j/k`, `PgUp/PgDn`, `g/G`).
- Composer with full editing keys, history, `Shift+Enter` newlines, and a
  `/` command palette (`/agent`, `/compact`, `/model`, `/sessions`, `/new`,
  `/settings`, `/theme`, `/images`, `/language`, `/screen-reader`, `/find`, `/mouse`, `/animations`, `/clear`, `/help`,
  `/undo`, `/checkpoints`, `/copy`, `/tool`, `/export`, `/skill`, `/quit`) plus command templates from `.tippletree/commands` and
  `~/.config/tippletree/commands`, and an `@` file mention picker.
- Notifications: when a turn ends or a tool needs approval while the terminal
  is unfocused, the TUI rings the bell and sends an OSC 777 desktop
  notification; the settings overlay toggles notifications and their sound,
  `tui.toml` sets `notify_command` to run a custom notifier, and
  `tipple notify` sends the same notification from scripts.
- Memory: `/memory` opens an overlay listing global and project memory
  entries with scope tags; press `a` to add from a prompt (`Tab` toggles
  global/project) and `d` to remove the selected entry. The settings overlay
  shows a Memory row with the entry count.
- Workspaces: `/cwd [path]` switches the session root (new session rooted
  there), with a picker overlay that browses from the current folder upward or
  accepts a typed path, fuzzy-filters recent projects from
  `<state dir>/workspaces.json`, and the status bar shows the workspace name,
  git branch, and a diagnostics marker after edits.
- Diagnostics tool cards show clean/error/warning counts in the title and
  color error lines red and warning lines yellow, compactly when collapsed.
- Command palette (`Ctrl+P`, or `Ctrl+X` then `p`) listing app actions —
  sessions, export, model switching, agents, skills, themes, side-panel tabs,
  and keybinding help — with fuzzy matching, recent choices first, and
  shortcut hints; `/` keeps the prompt-level slash palette.
- Side panel (`Ctrl+B`) with Files, Diff, Todo, Usage, Git, Sessions, Jobs, and Map tabs; `/diff`
  jumps to the Diff tab for the current workspace changes and the Files
  tab refreshes after write/edit tools.
- Built-in premade agents: `general`, `build`, `plan`, `explore`, `debug`,
  `review`, `test`, `docs`, `refactor`, `git`, `security`, `explain`, `perf`,
  and `migrate` ship in the binary with prompts, tool allowlists, permission
  postures, and default model roles; user files of the same name override them
  and listings show `builtin` vs user source.
- Prompt snippet library: built-in `explain`, `review`, `tests`, `refactor`,
  and `commit` snippets plus user snippets in config/project `snippets/*.md`,
  listed and shown by `tipple snippets list|show`, expandable with
  `/snippet <name> [args]` in chat and the TUI.
- Role-based model routing (`[roles]` planner/coder/summariser/subagent plus per-tool overrides): per-role provider, model, reasoning effort, ordered fallback routes with backoff, auth-failure reporting, cost-aware summariser defaults, and `tipple models roles`.
- Policy presets (`strict` / `balanced` / `yolo`) that set a baseline for tool
  permissions, Safeguard mode, subagents, and auto-PR, plus a JSONL tool-call
  audit log (`tipple audit-log`); see [docs/policy.md](docs/policy.md).
- Watch mode: `tipple watch <command>` (for example `tipple watch cargo test -p foo`)
  re-runs a failing command, hands the failure tail to the agent or a `--fix`
  shell command, and repeats until it passes; see [docs/watch.md](docs/watch.md).
- Swarm mode: shared task board (`T-N` tasks with owner, branch, notes) and a
  FIFO merge queue (`Q-N` items) in the state directory, driven by the
  `swarm_board` / `swarm_queue` tools and `tipple swarm board|add|claim|done|queue|push|merge`;
  see [docs/swarm.md](docs/swarm.md).
- Agent teams: named teammate rosters under `[teams.<name>]` (agent type, role,
  model, turn budget) that the main agent orchestrates with `team_task` —
  teammates keep their conversation between calls — and `team_parallel`;
  `tipple run --team <name>` and `tipple team list|show`; see
  [docs/teams.md](docs/teams.md).
- Default TippleTree brand theme (Canopy Green, Deep Canopy, Ink, Snow) with
  splash bulb light-up, streaming pulse, tool spinner, completion flourish,
  and reduced-motion controls.
- Blame the commit (auto-bisect): `tipple bisect --test "<cmd>"` and the
  `bisect` tool narrow a failing check to the introducing commit using
  throwaway git worktrees, bounded attempts, culprit diff, and revert hint;
  see [docs/bisect.md](docs/bisect.md).
- Debugger-driven agent (DAP): `debug_launch`, `debug_breakpoint`,
  `debug_step`, `debug_inspect`, and `debug_stop` tools over a JSON debug
  adapter client for LLDB (Rust/C/C++), debugpy (Python), and Node adapters,
  with breakpoints, stepping, stack frames, locals, evaluate, watches, and a
  compact variables panel; see [docs/debugging.md](docs/debugging.md).
- Persistent shell session: the `shell` tool keeps one bash process so cwd,
  env, aliases, and history persist between calls, with timeout reset and
  `[tools.shell] persistent = false` for one-off commands; see
  [docs/shell.md](docs/shell.md).
- Repo map: `repo_map` tool, `tipple map`, and the TUI Map panel tab list each supported source file's symbols and resolved dependencies, ranked by dependency centrality (PageRank over the file graph); see [docs/repo-map.md](docs/repo-map.md).
- Test-impact mapping: `test_impact` tool and `tipple impact [files...] [--json]` map changed files to the tests likely affected by naming convention (Rust, TypeScript/JavaScript, Python, Go) and by the dependency graph; see [docs/test-impact.md](docs/test-impact.md).
- Hotspot analysis: `hotspots` tool and `tipple hotspots [path] [--days N] [--limit N] [--json]` rank source files by git churn times tree-sitter cyclomatic complexity; see [docs/hotspots.md](docs/hotspots.md).
- HTTP client tool: `http_request` calls an HTTP API with method, URL, query, headers, JSON/form/text body, timeout and redirect control, auth resolved from an `env:`/`[secrets] refs` reference, and responses with secrets, cookies, and API-key headers redacted to `***`; see [docs/http-client.md](docs/http-client.md).
- Failure log analyzer: `tipple failure-log [file|-] [--context N] [--top N] [--json]` extracts frames from Rust panics, Cargo test failures, Python tracebacks, JavaScript/TypeScript stacks, Go panics, and compiler errors, resolves them to workspace source with context lines and the last commit per file, and ranks likely culprits; see [docs/commands.md](docs/commands.md).
- Structural search and AST edits: `ast_search` (tree-sitter queries across
  Rust, TypeScript/JavaScript, Python, and Go) and `ast_edit` (capture-based
  replacements and identifier renames with preview), see
  [docs/ast.md](docs/ast.md).
- Toolchain bootstrap: the `toolchain_bootstrap` tool detects missing Rust,
  Node.js, Python, and Go toolchains and offers rustup, nvm, uv, or Go
  tarball installers behind a plan-plus-confirmation flow; see
  [docs/bootstrap.md](docs/bootstrap.md).
- Runtime detection: the `runtime_detect` tool lists installed node, python,
  go, and rust runtimes from nvm, pyenv, uv, rustup, and mise, matches them
  against `.nvmrc`, `package.json` engines, `.python-version`,
  `pyproject.toml`, `rust-toolchain.toml`, and `go.mod`, and prepends the
  resolved toolchains to `PATH` for test, build, and package commands; see
  [docs/runtimes.md](docs/runtimes.md).
- Fix-the-build loop: the `fix_build` tool runs the project build check,
  applies the project's auto-fixer (cargo fix, eslint --fix, ruff --fix,
  gofmt), and repeats until the build is clean, the error signature stops
  changing, or the attempt cap is reached; see
  [docs/fix-build.md](docs/fix-build.md).
- Test runner integration: the `test_run` tool detects cargo, go, vitest,
  jest, npm, and pytest runners, applies name filters, and returns
  structured pass/fail counts with failing test names, files, lines, and
  messages; see [docs/testing.md](docs/testing.md).
- Lint and coverage loops: `lint` (cargo clippy, eslint, ruff, go vet) and
  `coverage` (cargo llvm-cov, go cover, jest, pytest-cov) tools with structured
  results and auto-detection, optional `[tools.lint] auto_after_edit` appending
  lint issues to edit results; see [docs/quality.md](docs/quality.md).
- Repository health dashboard: `tipple health [path...]` and the
  `repo_health` tool report test files and cases, coverage from existing
  reports, dependency counts and lockfile age, open issues, and git churn
  hotspots, with `--json` and a self-contained `--html` dashboard for several
  repositories side by side; see [docs/health.md](docs/health.md).
  results and auto-detection, uncovered line ranges in coverage results,
  optional `[tools.lint] auto_after_edit` appending lint issues to edit
  results, and `tipple testgen` / `--agent testgen` coverage-guided test
  writing; see [docs/quality.md](docs/quality.md).
- Dependency upgrades: `tipple upgrades` queries `cargo update --dry-run`,
  `npm outdated --json`, `pip list --outdated --format json`, and
  `go list -u -m -json all`, groups proposals into safe (patch/minor) and
  risky (major, 0.x minor) with changelog links and audit-matched advisory
  summaries, and `--apply` runs the lockfile update per package followed by
  the ecosystem test suite; see [docs/upgrades.md](docs/upgrades.md).
- Dependency audit: `tipple audit` and the `dependency_audit` tool run
  `cargo audit`, `npm audit`, or `pip-audit` and return vulnerabilities sorted
  by severity with fixed versions and advisory links, with `--fix` for the
  ecosystem fixer and `[tools.audit] auto_after_edit` appending `[audit]`
  findings when an edit touches a dependency manifest; see
  [docs/quality.md](docs/quality.md).
- Package manager tools: `package_projects` (manifest, manager, lockfile
  and dependency detection), `package_add`, and `package_remove` for cargo,
  npm, pnpm, yarn, uv, and pip with dry-run planning, ask-permission
  confirmation, manifest and lockfile snapshots with rollback on failure,
  and `requirements.txt` upkeep; see [docs/packages.md](docs/packages.md).
- Prompt-injection guard: content from `read`, `web_fetch`, `web_search`, and
  issue tracker tools is scanned for instruction overrides, role overrides,
  system-prompt exfiltration, concealment requests, chat-template markers, and
  hidden characters; flagged output is wrapped in an `<untrusted-content>`
  block with a warning, and `tipple safeguard check --injection <text>` checks
  text directly; see [docs/safeguard.md](docs/safeguard.md).
- Snapshot sandbox: `tipple snapshot` and the `snapshot` tool fork the workspace
  tree before risky shell commands (`rm`, `git reset`, `git clean`, installs,
  ...) and roll back restored and removed files on demand; limits and
  auto-snapshot are configurable under `[tools.snapshot]`; see
  [docs/snapshots.md](docs/snapshots.md).
- Todo graph and planning: `todo` items accept `depends_on` ids and come back
  in dependency order with ready and blocked markers, rejecting cycles and
  unknown ids; the new `plan` tool creates a dependency-ordered plan and lists
  the tasks whose prerequisites are done; dependencies persist with the
  session; see [docs/planning.md](docs/planning.md).
- Handoff notes: when a run hits `max_turns` or a provider error switches the
  loop to a fallback model, a short system note with the reason, original
  goal, last step, and open todos is written into the session and the running
  history so the next turn or model continues cleanly.
- Patch tool: `patch` reviews a unified diff before writing (`apply` defaults
  to `false` and returns per-file actions plus the resulting diff), refuses
  the whole patch when any hunk conflicts or a file changed since it was last
  read, and applies multi-file changes atomically with rollback if a write
  fails partway; see [docs/patch.md](docs/patch.md).
- Tool output compression: tool results over `[tools.tool_output] max_chars`
  (default 20,000) are saved to the state directory and replaced with a
  head/tail summary that names the stored id; the `tool_output` tool pages,
  greps, or lists those stored results so the full text stays addressable
  without sitting in context; see [docs/tool-output.md](docs/tool-output.md).
- Rust support: Cargo project/edition/target detection, JSON diagnostics
  after edits, Cargo build/check/test/clippy/fmt tasks, rustfmt/clippy
  auto-fix, and rust-analyzer diagnostics, hover, definition, and symbols.
- Language servers (`lsp` tool): a generic LSP client for TypeScript and
  JavaScript (`typescript-language-server`), Python (`pyright-langserver`,
  `pyright`, `pylsp`), Go (`gopls`), and Rust (`rust-analyzer`) with
  automatic server detection, initialize/didOpen/didChange handling,
  diagnostics for edited files appended to edit results, hover, definition,
  document symbols, find references, multi-file rename, and code action
  listing/apply; see [docs/lsp.md](docs/lsp.md).
- Browser automation: `browser` drives a headless Chromium/Chrome session
  over the DevTools protocol — navigate, click, type, evaluate, read text, wait
  for selectors, set the viewport, and capture screenshots; see
  [docs/browser.md](docs/browser.md).
- Documentation lookup: `docs_lookup` fetches and cites Rust std pages, crate
  docs on docs.rs, and the project's own markdown docs; see
  [docs/docs-lookup.md](docs/docs-lookup.md).
- Data tools: `sql` for SQLite files, PostgreSQL, and MySQL queries and schema
  inspection, and `csv` for column summaries, previews, and filtered or sorted
  row queries; see [docs/data.md](docs/data.md).
- Notebooks (`notebook` tool): read Jupyter `.ipynb` cells and stored outputs,
  execute code cells in order with the local `python3`, capture stdout, stderr,
  trailing expression values, and tracebacks, and write outputs and execution
  counts back; see [docs/notebook.md](docs/notebook.md).
- Interactive Git panel tab with branch ahead/behind counts, staged/unstaged/untracked
  entries, branches, stashes, in-progress operations/conflicts, and staged diff
  previews; `/git` in the TUI and chat runs status, stage/unstage/hunk/line staging,
  discard with confirmation, commit/amend, branches, stash, fetch/pull/push, PR
  creation, log/blame, and conflict resolution. The status bar shows the short
  workspace path, git branch with dirty count, agent mode, permission mode, and an
  undo hint when checkpoints exist.
- Consensus edits: `[second_opinion] consensus = true` asks a different model
  route to approve each `write`/`edit`/`apply_patch` tool call before it runs,
  rejecting unsafe changes with the reviewer's reason (set `consensus_tools`
  to change the gated tools or `block_on_unavailable` to fail closed).
- Context compaction v2: compaction is budget-aware (`threshold × context
  window`) and keeps the task statement, open files, decisions, and per-file
  memory snippets verbatim in the compacted summary; `/compact preview` in the
  TUI and chat shows what will be kept, summarized, and dropped first.
- Failure triage: failed `shell` results append a `[failure triage]`
  classification line, and the `triage_failure` tool classifies build, test,
  permission, dependency, network, timeout, runtime, and not-found failures
  with next-step hints.
- Capability probing: the `probe_capabilities` tool reports a model's context
  window, max output tokens, tool-calling support, image input support, and
  pricing from the curated catalog without a network call.
- Update notice: the TUI checks GitHub releases at most once a day (cached
  in the state dir, never blocking startup) and shows an `update available`
  hint in the status bar; turn it off with `[general] check_for_updates = false`.
- Usage and budgets: `/usage` opens the Usage side panel (today, last seven
  days, by model, by provider, with bar charts) from the real usage ledger;
  `[budget] session_usd` / `daily_usd` caps raise warning notices at each
  `budget.warn_at` threshold (default 80%) and stop the turn at the cap.
  `tipple usage` prints the same breakdown and `tipple doctor` lists
  configured caps.
- Offline mode: `--offline`, `TIPPLETREE_OFFLINE=1`, or `[general] offline = true`
  blocks network tools (`web_search`, `web_fetch`, issue trackers), skips
  update checks, and registers only local model providers (`ollama` or a
  localhost `base_url`).
- Update channels: `[general] update_channel` and `tipple update --channel`
  choose `stable`, `beta` (pre-releases), or `nightly` (all published releases)
  for both the updater and the TUI update notice.
- `/undo` reverts the latest file checkpoint; `/checkpoints` lists them
  (time, tool, path) and lets you pick one to revert to.
- Skills: `/skill <name>` runs a loaded skill (fuzzy picker when the name is
  omitted); the settings overlay shows how many skills are loaded.
- Terminal integration: window title follows the session title or first
  prompt (restored on exit), `Ctrl+Shift+Y` copies the last assistant
  reply, `/tool` expands the last tool output, and `/export [path]` writes
  the transcript as markdown. A long turn that finishes while the terminal
  is unfocused rings the bell and sends an OSC 777 notification (toggle in
  settings).
- Approval overlay for tool permission prompts: shows the tool, concrete args
  (command/path/query), a risk badge (`read`/`write`/`exec`/`network`), and the
  pattern `a` would grant (`y` allows once, `a` persists an allow rule to
  `[tools] rules`, `d`/`Enter`/`Esc` deny — never defaults to allow).
  `/permissions` lists config rules and session grants, toggles decisions, and
  removes session grants; `Esc` cancels a running turn, `Ctrl+C` twice exits.
- Friendly error handling: provider/loop failures map to actionable messages
  (missing key, auth, rate limit, context overflow, network, model, quota)
  with class-specific `tipple run` exit codes, `--verbose` raw detail, and a
  dismissible TUI error card with auth-help shortcut.
- PDF transcript export (`tipple sessions export <id> --format pdf -o file`,
  TUI `/export pdf`): built-in A4 PDF writer with Helvetica text, per-turn
  headings, reasoning and tool calls, wrapped lines, and a token/cost footer.
- Shareable HTML transcript export (`tipple sessions export <id> --format
  html`, TUI `/export html`): one self-contained themed file with collapsible
  reasoning, tool cards, highlighted code, and token/cost footer.
- Customizable keybindings via `[keys]` in config.toml, with `tipple keys`
  listing actions/chords and `tipple keys set <action> <chord>` to remap;
  `keys.preset` / `tipple keys preset` applies built-in `vim`, `emacs`, or
  `chrome` profiles (individual actions still override the preset), and
  invalid entries and conflicts warn and keep the first binding.
- Multi-session tabs with per-tab workers: `Ctrl+T` new tab, `Ctrl+W` close
  (confirming when a turn is streaming), `Alt+1..9`/`Ctrl+Tab` switch;
  background tabs keep streaming while each tab keeps its own transcript,
  composer draft, scroll position, and session.
- Workspace search overlay (`Ctrl+Shift+F` or `/search <query>`): background
  content search with debounce, include-glob and case-sensitivity filters,
  matches grouped by file with line numbers and snippets, capped results with
  a more indicator, and `Enter` opens the selected match at its line.
- Open file references from the transcript (`Enter`/`o`) and `/open
  <path>[:line]` in your configured editor (`[general] editor` or `$EDITOR`,
  falling back to `nvim`/`vim`/`nano`), with the TUI suspended and redrawn on
  return; the Files panel lists files touched this session.
- Edit and resend: `Up` on an empty composer or `/edit` loads the last user
  message, and `Enter` rewinds the session to that point and starts a fresh
  turn; `/rewind [n]` picks an earlier user turn (offering to revert file
  checkpoints made after it), with `tipple run --resume <id> --rewind <n>`
  parity on the CLI.
- Session forking: `/fork [label]` in the TUI and chat branches the current
  session at its transcript, and `tipple sessions fork|forks|compare` (with
  app-server `session/fork`, `session/forks`, `session/compare`) creates,
  lists, and compares independent forks.
- Optional diagnostics: `--log-level` or `[general] log_level` writes a
  size-rotated, secret-scrubbed log to the state directory, panics leave a
  `crash-*.log` report with a printed path, and `tipple doctor` lists the log
  directory and last crash.
- Transcript find (`Ctrl+F`, `n/N` to jump) and visual copy mode (`v` in
  transcript focus, copied with OSC 52 — no external clipboard tool); the
  explain hotkey (`Ctrl+Shift+E`, `/explain [text]`, or `e` in visual mode)
  sends selected transcript blocks, the composer draft, or the last tool
  command to the agent in an "Explain this" prompt.
- Inline image previews (`/images`): an attached PNG opens in an overlay
  drawn with the terminal's kitty graphics or sixel protocol, with the
  protocol detected from `TERM`/`TERM_PROGRAM` and overridable through
  `TIPPLE_TREE_IMAGE_PROTOCOL`.
- Interface language (`en`, `es`, `de`, `fr`, via `TIPPLE_TREE_LANG` or
  `/language`) and accessibility controls: screen reader mode
  (`/screen-reader`, `TIPPLE_TREE_SCREEN_READER=1`) with high contrast,
  reduced motion, state-carrying terminal titles and reply announcements,
  plus `NO_COLOR` monochrome rendering.
- Seven built-in themes (`mono` default) plus custom TOML themes loaded from
  `~/.config/tippletree/themes/` and `.tippletree/themes/` (project overrides
  user; a starter template is written on first use; `tipple themes list` shows
  what is available), a `/theme editor` overlay that tunes the 16 colour
  tokens with live preview and saves a shareable `<name>.toml`, and a settings
  overlay (`Ctrl+,`) with live theme preview, mouse capture, and
  reduced-motion toggles.
- Session picker (`/sessions`): resume, create, rename, delete, search (ranked
  results show the matching turn and jump straight to it)
  (type to filter through the core search with matching snippets), export
  (`e`) or import (`i`) sessions, pin (`p`), tag (`t`), or move to a folder
  (`f`); pinned sessions sort first with `★`, tags and folders show in the
  picker, and titles show in the picker and status bar.
- Session metadata and transcript bookmarks: `tipple sessions tag|untag|pin|
  unpin|folder|bookmark|bookmarks|unbookmark` plus `--tag`, `--folder`, and
  `--pinned` list filters; in the TUI transcript `b` bookmarks the last reply
  (or the selected block in visual mode) and `B` jumps to the next bookmark.
- Agent modes (`Ctrl+G` or `/agent <name>`): `general`, `plan`, `explore`
  (read-only), `testgen` (test-generation mode), or a custom agent; the status
  bar shows the mode and the active permission mode (`auto` / `ask` / `plan`).

### Offline demo mode

Set `TIPPLETREE_DEMO=1` (or pass `--demo`) to run TippleTree with an
in-process scripted provider: no API key and no network are needed. Both
`tipple --demo` and `tipple run --demo "prompt"` stream a reasoning block,
a couple of tool calls (writing and reading `tipple-demo.md`), and a
markdown answer.

## Documentation

Every guide lives under [docs/](docs/); `tipple docs check` keeps this index, the
command reference, and the generated reference pages in sync.

### Reference

- [docs/commands.md](docs/commands.md) — every CLI command and flag with examples
- [docs/whats-new.md](docs/whats-new.md) — first-release summary for the 0.0.1-beta.1 tag notes
- [docs/examples.md](docs/examples.md) — ready-made TIPPLE.md, agents, commands, skills, env recipes, hooks, and a fully commented config.toml under [examples/](examples/README.md)
- [docs/reference/cli.md](docs/reference/cli.md) — generated CLI reference (`tipple docs generate`)
- [docs/reference/tools.md](docs/reference/tools.md) — generated built-in tool reference
- [docs/reference/slash-commands.md](docs/reference/slash-commands.md) — generated TUI slash-command reference
- `tipple docs site` — build a versioned, searchable static HTML site from these docs (`--out site`)
- [docs/configuration.md](docs/configuration.md) — full config.toml, tui.toml, and state layout reference
- [CHANGELOG.md](CHANGELOG.md) — what shipped in 0.0.1

### Installing, architecture, and security

- [docs/install.md](docs/install.md) — installing, updating, and portable mode
- [docs/release.md](docs/release.md) — release checklist: the release assistant, tagging, archive contents, and post-release verification
- [docs/compatibility.md](docs/compatibility.md) — compatibility matrix: OSes, terminals, providers, and models, with what CI checks
- [docs/artifacts.md](docs/artifacts.md) — `tipple artifacts` repository bundle: architecture diagram, report, changelog, PDFs, and index page
- [docs/semver.md](docs/semver.md) — `tipple semver` public API diff between two refs and the suggested version bump
- [docs/architecture.md](docs/architecture.md) — workspace crates and dependency direction
- [docs/security.md](docs/security.md) — how the harness constrains the model and tools
- [docs/hardening.md](docs/hardening.md) — the core panic-hardening check
- [docs/port-map.md](docs/port-map.md) — vendored upstream sources and how modules map to them
- [docs/repo-map.md](docs/repo-map.md) — repository map: symbols, dependency graph, ranking, tool, CLI, and TUI panel
- [docs/brand.md](docs/brand.md) — naming rules, logo files, palette, and the terminal mark
- [docs/tui-design.md](docs/tui-design.md) — the interactive TUI design brief
- [docs/web-ui.md](docs/web-ui.md) — the embedded browser UI served by `tipple serve --web`
- [docs/sync-hub.md](docs/sync-hub.md) — the sync hub: `tipple sync serve`, `connect`, `upload`, `download`, records, and conflicts
- [docs/server-protocol.md](docs/server-protocol.md) — app-server JSON-RPC methods and notifications

### Agents and the workspace

- [docs/agents.md](docs/agents.md) — user-defined agents and custom slash commands
- [docs/subagents.md](docs/subagents.md) — the `task` tool and parallel subagents
- [docs/teams.md](docs/teams.md) — agent teams with persistent teammates
- [docs/swarm.md](docs/swarm.md) — swarm mode: shared task board and merge queue
- [docs/shell.md](docs/shell.md) — the `shell` tool and persistent bash sessions
- [docs/jobs.md](docs/jobs.md) — background jobs: tool, CLI, TUI panel, and app-server events
- [docs/snapshots.md](docs/snapshots.md) — workspace snapshots for risky commands
- [docs/undo-tree.md](docs/undo-tree.md) — per-turn undo tree: list turns, diff, and restore a file or the tree
- [docs/long-session.md](docs/long-session.md) — bounded autonomous long sessions
- [docs/watch.md](docs/watch.md) — `tipple watch` runs a failing command and keeps fixing until it passes
- [docs/bisect.md](docs/bisect.md) — auto-bisect to blame the commit that broke a test
- [docs/review.md](docs/review.md) — review mode: approve, reject, or edit each diff hunk, the second-opinion gate, the repo review checklist, and multi-bot review
- [docs/hooks.md](docs/hooks.md) — lifecycle hooks under `[[hooks.entries]]`

### Tools and models

- [docs/ast.md](docs/ast.md) — structural search and AST edits
- [docs/lsp.md](docs/lsp.md) — language servers for TypeScript, Python, Go, and Rust
- [docs/debugging.md](docs/debugging.md) — debug adapter (DAP) client
- [docs/quality.md](docs/quality.md) — lint and coverage tools
- [docs/testing.md](docs/testing.md) — test runner detection, the structured `test_run` tool, `tipple test affected`, and the coverage loop
- [docs/fix-build.md](docs/fix-build.md) — the `fix_build` loop over build checks and auto-fixers
- [docs/packages.md](docs/packages.md) — package manager tools for cargo, npm/pnpm/yarn, and pip/uv
- [docs/runtimes.md](docs/runtimes.md) — runtime detection and toolchain PATH wiring for commands
- [docs/bootstrap.md](docs/bootstrap.md) — the `toolchain_bootstrap` tool for installing missing toolchains
- [docs/safeguard.md](docs/safeguard.md) — the built-in Safeguard safety layer for offensive security requests
- [docs/code-search.md](docs/code-search.md) — the `code_search` tool and `tipple code-search` symbol index
- [docs/kernels.md](docs/kernels.md) — the `kernel` tool for persistent python, node, and ruby sessions
- [docs/browser.md](docs/browser.md) — the `browser` tool for headless web app testing and screenshots
- [docs/docs-lookup.md](docs/docs-lookup.md) — the `docs_lookup` tool for std, crate, and project documentation with citations
- [docs/data.md](docs/data.md) — the `sql` and `csv` tools for database queries and CSV analysis
- [docs/notebook.md](docs/notebook.md) — the `notebook` tool for reading and executing Jupyter cells
- [docs/failure-triage.md](docs/failure-triage.md) — failure classification and the `triage_failure` tool
- [docs/failure-log.md](docs/failure-log.md) — `tipple failure-log` parses stack traces and CI logs, resolves frames, and ranks the likely culprit
- [docs/tool-output.md](docs/tool-output.md) — tool output compression for large results
- [docs/capabilities.md](docs/capabilities.md) — the `probe_capabilities` tool for context, output limits, and tool-calling support
- [docs/local-models.md](docs/local-models.md) — local model servers with Ollama and llama.cpp
- [docs/bench.md](docs/bench.md) — benchmarking model routes with `tipple bench`
- [docs/perf.md](docs/perf.md) — timing hot paths, stored baselines, and `tipple perf sample`
- [docs/evals.md](docs/evals.md) — eval suites, checks, and regression workflow
- [docs/mcp.md](docs/mcp.md) — MCP servers over stdio or streamable HTTP
- [docs/plugins.md](docs/plugins.md) — skill installs and the plugin manifest format

### Project setup, policy, and operations

- [docs/migrate.md](docs/migrate.md) — `tipple migrate` from CLAUDE.md, Cursor, Copilot, and Codex files
- [docs/conventions.md](docs/conventions.md) — `tipple conventions` repository conventions discovery
- [docs/env.md](docs/env.md) — environment recipes in `.tippletree/env.md` and `tipple env`
- [docs/container.md](docs/container.md) — container environments: `.tippletree/environment.toml`, the `shell` tool's task container, and `tipple container status|run`
- [docs/safe-mode.md](docs/safe-mode.md) — safe mode for untrusted repositories: no network, no installs, confined writes
- [docs/policy.md](docs/policy.md) — policy presets and the tool-call audit log
- [docs/secrets.md](docs/secrets.md) — provider keys from 1Password or Bitwarden secret managers
- [docs/triage.md](docs/triage.md) — `tipple issue triage` labels, duplicates, and assignment
- [docs/health.md](docs/health.md) — `tipple health` repository health dashboard
- [docs/dashboard.md](docs/dashboard.md) — `tipple dashboard` side-by-side workspace health and activity, HTML export, and `dashboard serve`
- [docs/worklog.md](docs/worklog.md) — `tipple worklog` time tracking
- [docs/telemetry.md](docs/telemetry.md) — local-only telemetry events and `tipple bug bundle`
- [docs/smoke.md](docs/smoke.md) — the one-command smoke test for a clean checkout
- [CHANGELOG.md](CHANGELOG.md) — what shipped in 0.0.1
- [docs/hotspots.md](docs/hotspots.md) — hotspot analysis: churn and complexity scoring, tool, and CLI
- [docs/http-client.md](docs/http-client.md) — `http_request` tool: request builder, secret-referenced auth, redaction
  [docs/security.md](docs/security.md), [docs/tui-design.md](docs/tui-design.md)

## Safeguard

TippleTree ships with **Safeguard**, a built-in safety layer that blocks
offensive security work — hacking, password/hash cracking, credential
stuffing or theft, malware, exploit delivery, third-party scanning, and DDoS
tooling — at both the user prompt and every tool call. Blocks name the
matched rule, explain why, and point to a legitimate alternative. Obfuscated
requests (base64/hex, spaced or leet words, Unicode confusables) are
normalized before classification. `[safeguard]` configures `mode`
(`strict` / `standard` / `off`), an explicit
`authorized_security_testing` switch that turns blocks into logged
confirmation prompts, and `exempt_hosts`; every block and override is
written to an audit log with `tipple safeguard status|check|log`. See
[docs/safeguard.md](docs/safeguard.md).

## Safe mode

For untrusted repositories, **safe mode** turns off the network, blocks
package installs, and confines writes to the workspace. Enable it per run with
`tipple --safe ...`, globally with `tipple config set safe_mode.enabled true`
or `TIPPLE_SAFE_MODE=1`, or per repository by committing an empty
`.tippletree/safe-mode` marker file. Subagents inherit it. See
[docs/safe-mode.md](docs/safe-mode.md).

## Configuration

API keys live in the OS keychain (`secret-tool`/libsecret, macOS Keychain) or a
`0600` fallback file, `[secrets] refs` can read them from 1Password (`op://vault/item/field`) or Bitwarden (`bw:<item>`) through their CLI instead, named config profiles switch per project, and running
TUI/chat/serve sessions hot-reload config edits.

Config lives at `~/.config/tippletree/config.toml` (or
`$XDG_CONFIG_HOME/tippletree/config.toml`), with state under
`~/.local/state/tippletree/`. If a `tippletree-data/` folder sits beside the
binary, TippleTree runs in portable mode and keeps config and state inside
it.

```toml
[general]
theme = "tippletree"                 # tippletree | dark | light | high-contrast | forest | sunset | custom name
default_provider = "anthropic"
default_model = "claude-sonnet-4-5"

[roles.coder]
model = "claude-sonnet-4-5"
provider = "anthropic"

[roles.summariser]
model = "claude-haiku-4-5"
provider = "anthropic"

[providers.anthropic]
api_key = "sk-..."

[tools]
default = "ask"                      # allow | ask | deny
```

Provider keys can also come from the environment (`ANTHROPIC_API_KEY`,
`OPENAI_API_KEY`, …); environment variables take precedence over config.
TUI preferences (sidebar width, mouse capture, reduced motion) are stored in
`~/.config/tippletree/tui.toml`.

## Architecture

The workspace is a dependency stack: `part/core` (providers, loop, tools,
session, config) → `part/tui` and `part/cli` (the `tipple`/`tt` binary), with
`part/updater` handling self-updates, `part/sandbox` providing process limits,
and `part/term` owning terminal rendering, layout, styles, input parsing, and
widgets. The TUI uses `tipple-term` directly and keeps `crossterm` only as its
input event backend. See [docs/architecture.md](docs/architecture.md) for the layering
and port map, [docs/tui-design.md](docs/tui-design.md) for the TUI design,
and [docs/install.md](docs/install.md) for installation and portable mode.

Build and test from a checkout:

```sh
cargo build
cargo test
```

## License

TippleTree is licensed under the MIT License — see [LICENSE](LICENSE).
Vendored upstream reference sources and their licenses are recorded in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
