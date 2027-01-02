# Generated CLI reference

Generated from the `tipple` command tree by `tipple docs generate`. Do not edit this
file by hand; rerun `tipple docs generate` after adding or changing a command or flag.

## Global options

| Flag | Description | Default |
| --- | --- | --- |
| `--agent <AGENT>` | Agent to run as: general, plan, explore, testgen, or a custom agent name |  |
| `--demo` | Use the offline scripted provider (same as TIPPLETREE_DEMO=1) |  |
| `--safe` | Safe mode for untrusted repositories: no network, no package installs, writes confined to the workspace |  |
| `--theme <THEME>` | Colour theme for the TUI: mono, tippletree, dark, light, high-contrast, forest, sunset, or a custom theme from `tipple themes list` |  |
| `--cwd <CWD>` | Working directory for the TUI workspace |  |
| `-i, --interactive` | Start the line-based interactive chat |  |
| `--log-level <LEVEL>` | File logging level: error, warn, info, debug, or off (default off) |  |
| `--profile <NAME>` | Use a named config profile for this run (overrides project and config selection; `none` disables) |  |
| `--offline` | Offline mode: refuse network calls and allow only local model providers |  |

## `tipple replay`

Replay a recorded session fixture offline

| Flag | Description | Default |
| --- | --- | --- |
| `<FIXTURE>` | Session fixture recorded from a previous run |  |
| `--prompt <PROMPT>` | Prompt to replay instead of the one stored in the fixture |  |
| `--json` | Print the replay result as JSON |  |

## `tipple conflicts`

Inspect and resolve merge conflicts

### `tipple conflicts list`

List files with unresolved merge conflicts

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Print the conflict list as JSON |  |

### `tipple conflicts show`

Show both sides of every conflict with context and recent commits

| Flag | Description | Default |
| --- | --- | --- |
| `<FILE>` | Conflicted file to show (defaults to all of them) |  |
| `--json` | Print the conflicts as JSON |  |

### `tipple conflicts resolve`

Resolve a conflicted file and print every choice made

| Flag | Description | Default |
| --- | --- | --- |
| `<FILE>` | Conflicted file to resolve |  |
| `--choose <SIDE>` | Resolution to apply: ours, theirs, or union |  |
| `--dry-run` | Print the resolved content without writing the file |  |
| `--verify` | Compile the affected crate after writing |  |

## `tipple init`

Initialize project or global Tipple files

| Flag | Description | Default |
| --- | --- | --- |
| `<PATH>` | Project directory to initialize | `.` |
| `--global` | Initialize global configuration instead of a project |  |
| `--force` | Overwrite existing template files |  |
| `--wizard` | Ask for provider, model, policy preset, and workspace, then write the config |  |

## `tipple migrate`

Import CLAUDE.md, Cursor, AGENTS.md, Codex, and Copilot files into TIPPLE.md and config

| Flag | Description | Default |
| --- | --- | --- |
| `--global` | Import into the global config directory instead of this project |  |
| `--apply` | Write the changes (dry run by default) |  |
| `--force` | Overwrite existing TIPPLE.md and config values |  |
| `--json` | Emit the report as JSON |  |

## `tipple conventions`

Discover repository conventions and write them into TIPPLE.md

| Flag | Description | Default |
| --- | --- | --- |
| `--apply` | Write the conventions block into TIPPLE.md |  |
| `--json` | Emit the discovered conventions as JSON |  |

## `tipple run`

Run a prompt in one shot

| Flag | Description | Default |
| --- | --- | --- |
| `<PROMPT>` | Prompt to send |  |
| `-m, --model <MODEL>` | Model to use |  |
| `--provider <PROVIDER>` | Provider to use |  |
| `--fallback-model <MODEL>` | Model to try after the primary model fails or is rate limited (repeatable) |  |
| `--cwd <CWD>` | Working directory for tools |  |
| `--max-turns <MAX_TURNS>` | Maximum agent turns |  |
| `--read-only` | Expose only read-only tools (read, glob, grep) for this session |  |
| `--subagent <AGENT>` | Run as a subagent agent type (built-in or custom) |  |
| `--team <TEAM>` | Run as the orchestrator of a configured agent team |  |
| `--json` | Emit agent events as JSON lines |  |
| `--verbose` | Include raw provider error detail on stderr |  |
| `--resume <RESUME>` | Resume a saved session id |  |
| `--rewind <REWIND>` | With --resume, drop the last N user turn(s) before running |  |
| `--long` | Run as a bounded autonomous long session |  |
| `--start-at <START>` | Long session start: now, HH:MM, or in 30m |  |
| `--min-duration <SECS>` | Minimum long session duration |  |
| `--max-duration <SECS>` | Maximum long session duration |  |
| `--tick-secs <SECS>` | Long session tick cadence |  |
| `--check-in-secs <SECS>` | Long session check-in interval |  |
| `--turn-budget <USD>` | Per-tick long session budget cap |  |
| `--total-budget <USD>` | Total long session budget cap |  |
| `--goal <GOAL>` | Long session goal |  |
| `--image <PATH>` | Attach an image to the prompt (repeatable) |  |
| `--override-second-opinion <REASON>` | Override blocking second-opinion findings with a logged reason |  |
| `--pr` | Open a pull request for the workspace changes after a successful run |  |

## `tipple chat`

Start a line-based interactive chat without the full TUI

| Flag | Description | Default |
| --- | --- | --- |
| `--resume <RESUME>` | Resume a saved session id |  |
| `-m, --model <MODEL>` | Model to use |  |
| `--provider <PROVIDER>` | Provider to use |  |
| `--max-turns <MAX_TURNS>` | Maximum agent turns per message |  |
| `--read-only` | Expose only read-only tools (read, glob, grep) for this session |  |

## `tipple models`

List available models

| Flag | Description | Default |
| --- | --- | --- |
| `<PROVIDER>` | Only list models for this provider, or `roles`/`routes` for the routing tables |  |
| `--roles` | Show the configured model role table |  |
| `--routes` | Show resolved model routes with the reason each was chosen |  |

## `tipple provider`

Probe provider health: latency, model list, and quota

### `tipple provider status`

Probe each configured provider for latency, model list, and quota

| Flag | Description | Default |
| --- | --- | --- |
| `<PROVIDER>` | Only probe this provider |  |
| `--json` | Print the probe result as JSON |  |
| `--timeout-ms <TIMEOUT_MS>` | Give up on a provider that does not answer within this many milliseconds | `10000` |

## `tipple auth`

Manage provider authentication

### `tipple auth set`

Store an API key for a provider

| Flag | Description | Default |
| --- | --- | --- |
| `<PROVIDER>` | Provider name |  |
| `<KEY>` | API key (prompted when omitted) |  |

### `tipple auth remove`

Remove a stored API key for a provider

| Flag | Description | Default |
| --- | --- | --- |
| `<PROVIDER>` | Provider name |  |

### `tipple auth migrate`

Move plaintext API keys from config.toml into the secret store

### `tipple auth status`

Show which providers resolve from env, keychain, file, or config

## `tipple sessions`

List, search, export, import, or prune saved sessions

| Flag | Description | Default |
| --- | --- | --- |
| `--search <SEARCH>` | Search sessions for text |  |
| `--cwd <CWD>` | Only search sessions from this working directory |  |
| `--model <MODEL>` | Only search sessions using this model |  |
| `--since <SINCE>` | Only search sessions updated within the last N days |  |
| `--live` | Only show sessions currently hosted by a running server |  |
| `--tag <TAGS>` | Only show sessions with this tag (repeatable) |  |
| `--folder <FOLDER>` | Only show sessions in this folder |  |
| `--unfiled` | Only show sessions that have no folder |  |
| `--pinned` | Only show pinned sessions |  |

### `tipple sessions list`

List saved sessions, optionally only live ones

| Flag | Description | Default |
| --- | --- | --- |
| `--live` | Only show sessions currently hosted by a running server |  |
| `--tag <TAGS>` | Only show sessions with this tag (repeatable) |  |
| `--folder <FOLDER>` | Only show sessions in this folder |  |
| `--unfiled` | Only show sessions that have no folder |  |
| `--search <SEARCH>` | Only show sessions whose id, title, label, model, cwd, folder, or tags contain this text |  |
| `--pinned` | Only show pinned sessions |  |

### `tipple sessions folders`

List the folders sessions are filed under, with session counts

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit the folder counts as JSON |  |

### `tipple sessions export`

Export a session as JSON, markdown, HTML, cast, PDF, OpenAI, or Anthropic

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |
| `--format <FORMAT>` | Output format: json, md, html, cast (asciinema v2), pdf, openai, or anthropic | `md` |
| `-o, --output <OUTPUT>` | Write to a file instead of stdout |  |

### `tipple sessions compact`

Rewrite a session file losslessly, dropping superseded records

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |
| `--write` | Rewrite the session file in place (dry run otherwise) |  |
| `--json` | Print the compaction result as JSON |  |

### `tipple sessions import`

Import a session from JSON, OpenAI, or Anthropic messages

| Flag | Description | Default |
| --- | --- | --- |
| `<FILE>` | Path to an exported JSON or message file |  |
| `--format <FORMAT>` | Input format: auto, json, openai, or anthropic | `auto` |

### `tipple sessions long`

Resume an interrupted long session

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Long session id |  |

### `tipple sessions search`

Search indexed sessions by text

| Flag | Description | Default |
| --- | --- | --- |
| `<QUERY>` | Query text (terms are AND-ed; wrap words in quotes for a phrase) |  |
| `--cwd <CWD>` | Only search sessions from this working directory |  |
| `--model <MODEL>` | Only search sessions using this model |  |
| `--since <SINCE>` | Only search sessions updated within the last N days |  |
| `--limit <LIMIT>` | Maximum number of sessions to return | `20` |
| `--json` | Emit ranked results as JSON |  |

### `tipple sessions fork`

Fork a session into an independent branch

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id to fork |  |
| `--at-turn <N>` | Fork after this user turn (defaults to the current end) |  |
| `--at-message <N>` | Fork after this message index, counted from 1 |  |
| `--name <LABEL>` | Label for the fork |  |

### `tipple sessions forks`

List forks of a session

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Parent session id |  |
| `--json` | Emit forks as JSON |  |

### `tipple sessions compare`

Compare two sessions' turns, files, and usage side by side

| Flag | Description | Default |
| --- | --- | --- |
| `<A>` | First session id |  |
| `<B>` | Second session id |  |
| `--json` | Emit the comparison as JSON |  |

### `tipple sessions reindex`

Rebuild the session search index

### `tipple sessions rm`

Delete a saved session along with its index entry

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |

### `tipple sessions prune`

Delete sessions older than a number of days

| Flag | Description | Default |
| --- | --- | --- |
| `--older-than <OLDER_THAN>` | Remove sessions not updated in this many days |  |

### `tipple sessions diff`

Compare the transcripts of two sessions

| Flag | Description | Default |
| --- | --- | --- |
| `<LEFT>` | Session id of the baseline run |  |
| `<RIGHT>` | Session id of the candidate run |  |
| `--json` | Emit the diff as JSON |  |
| `--only-changes` | Only show entries that differ between the runs |  |
| `--include-thinking` | Include reasoning blocks when comparing |  |
| `--ignore-whitespace` | Ignore whitespace differences in text |  |
| `--max-chars <MAX_CHARS>` | Truncate each displayed side to this many characters (0 for no limit) | `500` |
| `-o, --output <OUTPUT>` | Write the diff to a file instead of stdout |  |

### `tipple sessions tag`

Add tags to a session

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |
| `<TAGS>` | Tags to add |  |

### `tipple sessions untag`

Remove tags from a session

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |
| `<TAGS>` | Tags to remove |  |

### `tipple sessions pin`

Pin a session to the top of the list

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |

### `tipple sessions unpin`

Unpin a session

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |

### `tipple sessions folder`

Set or clear a session folder

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |
| `<NAME>` | Folder name (omit to clear) |  |

### `tipple sessions bookmarks`

List transcript bookmarks for a session

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |

### `tipple sessions bookmark`

Bookmark a message in a session transcript

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |
| `<MESSAGE_INDEX>` | Message index |  |
| `<LABEL>` | Optional label |  |

### `tipple sessions unbookmark`

Remove a transcript bookmark

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |
| `<MESSAGE_INDEX>` | Message index |  |

## `tipple pr`

Commit, push, and open a pull request for workspace changes

| Flag | Description | Default |
| --- | --- | --- |
| `--title <TITLE>` | Pull request title |  |
| `--body <BODY>` | Pull request body in markdown |  |
| `--branch <BRANCH>` | Branch to create or use |  |
| `--base <BASE>` | Base branch (defaults to origin/HEAD, then main/master) |  |
| `--draft` | Open the pull request as a draft |  |
| `--label <LABELS>` | Label to add (repeatable) |  |
| `--issue <ISSUE>` | Issue number to close |  |
| `--message <MESSAGE>` | Commit message override |  |
| `--verify <VERIFICATION>` | Verification step for the PR body (repeatable) |  |
| `--json` | Emit the result as JSON |  |

### `tipple pr create`

Commit, push, and open a pull request

| Flag | Description | Default |
| --- | --- | --- |
| `--title <TITLE>` | Pull request title |  |
| `--body <BODY>` | Pull request body in markdown |  |
| `--branch <BRANCH>` | Branch to create or use |  |
| `--base <BASE>` | Base branch (defaults to origin/HEAD, then main/master) |  |
| `--draft` | Open the pull request as a draft |  |
| `--label <LABELS>` | Label to add (repeatable) |  |
| `--issue <ISSUE>` | Issue number to close |  |
| `--message <MESSAGE>` | Commit message override |  |
| `--verify <VERIFICATION>` | Verification step for the PR body (repeatable) |  |
| `--json` | Emit the result as JSON |  |

### `tipple pr review`

Read review comments, apply suggested fixes, reply, and re-request review

| Flag | Description | Default |
| --- | --- | --- |
| `<NUMBER>` | Pull request number |  |
| `--dry-run` | List the comments that would be addressed without changing anything |  |
| `--apply` | Apply suggested fixes, reply in-thread, resolve threads, and push |  |
| `--max-comments <MAX_COMMENTS>` | Maximum comments to address in one pass |  |
| `--repo <REPO>` | Repository in owner/repo form |  |
| `--json` | Emit the report as JSON |  |

### `tipple pr narrative`

Generate a pull request narrative from the diff and linked issue

| Flag | Description | Default |
| --- | --- | --- |
| `--base <BASE>` | Base branch or ref to compare against |  |
| `--issue <ISSUE>` | Issue reference to link (for example 12 or TIP-13) |  |
| `--title <TITLE>` | Pull request title override |  |
| `--verify <VERIFICATION>` | Verification step (repeatable) |  |
| `-o, --out <OUT>` | Write the narrative to a file |  |
| `--json` | Emit the narrative as JSON |  |

## `tipple ci`

Watch pull request CI checks and attempt fixes on failure

### `tipple ci watch`

Watch a pull request's CI checks and attempt fixes on failure

| Flag | Description | Default |
| --- | --- | --- |
| `<NUMBER>` | Pull request number |  |
| `--once` | Check the current status once and exit |  |
| `--no-fix` | Report failures without attempting automatic fixes |  |
| `--interval <INTERVAL>` | Override the poll interval in seconds |  |
| `--max-attempts <MAX_ATTEMPTS>` | Override the maximum fix attempts |  |
| `--repo <REPO>` | Repository in owner/repo form |  |
| `--json` | Emit the final report as JSON |  |

## `tipple issue`

List, show, create, comment, label, assign, or close issues

### `tipple issue list`

List or search issues

| Flag | Description | Default |
| --- | --- | --- |
| `<QUERY>` | Search text |  |
| `--state <STATE>` | Filter state: open, closed, or all |  |

### `tipple issue show`

Show one issue with comments

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Issue number or identifier |  |

### `tipple issue create`

Create an issue

| Flag | Description | Default |
| --- | --- | --- |
| `<TITLE>` | Issue title |  |
| `--body <BODY>` | Issue body |  |
| `--label <LABELS>` | Label to add (repeatable) |  |

### `tipple issue comment`

Comment on an issue

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Issue number or identifier |  |
| `<TEXT>` | Comment body |  |

### `tipple issue close`

Close an issue

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Issue number or identifier |  |

### `tipple issue label`

Add labels to an issue

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Issue number or identifier |  |
| `<LABELS>` | Labels to add |  |

### `tipple issue assign`

Assign an issue to a user

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Issue number or identifier |  |
| `<ASSIGNEE>` | Assignee login |  |

### `tipple issue triage`

Triage open issues: labels, duplicates, assignee, and a plan

| Flag | Description | Default |
| --- | --- | --- |
| `<IDS>` | Issue numbers or identifiers to triage (default: all open) |  |
| `--apply` | Apply labels, assignee, and the plan comment |  |
| `--no-comment` | Do not comment the plan when applying |  |
| `--limit <LIMIT>` | Maximum issues to triage |  |

## `tipple ship`

Pick an issue, plan it, implement it, test it, and open a pull request

| Flag | Description | Default |
| --- | --- | --- |
| `<ISSUE>` | Issue number or identifier (omit with --pick) |  |
| `--pick` | Pick the next open issue instead of naming one |  |
| `--label <LABEL>` | Restrict --pick to issues with this label |  |
| `-p, --plan-only` | Plan the work only and stop |  |
| `--no-plan` | Skip the planning stage |  |
| `--test-command <TEST_COMMAND>` | Test command to run before opening the pull request |  |
| `--draft` | Open the pull request as a draft |  |
| `--no-pr` | Implement and test without opening a pull request |  |
| `--provider <PROVIDER>` | Provider to run the agent with |  |
| `--model <MODEL>` | Model to run the agent with |  |
| `--max-turns <MAX_TURNS>` | Turns allowed per agent stage |  |
| `--json` | Emit the ship report as JSON |  |

## `tipple commit`

Scan staged changes for secrets, then commit

| Flag | Description | Default |
| --- | --- | --- |
| `-m, --message <MESSAGE>` | Commit message (generated when omitted) |  |
| `--all` | Stage all changes before committing |  |
| `--scan-only` | Scan for secrets without committing |  |
| `--allow-secrets` | Commit even when the secret scan finds matches |  |
| `--sign` | Sign the commit |  |
| `--json` | Emit the result as JSON |  |

## `tipple signing`

Show or configure commit signing (SSH or GPG)

### `tipple signing status`

Show the commit signing configuration

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit the status as JSON |  |

### `tipple signing setup`

Configure commit signing (ssh key or gpg key id)

| Flag | Description | Default |
| --- | --- | --- |
| `--format <FORMAT>` | Signing format: ssh or gpg | `ssh` |
| `--key <KEY>` | SSH key path or GPG key id |  |
| `--email <EMAIL>` | Email for the allowed signers entry |  |
| `--json` | Emit the status as JSON |  |

## `tipple protect`

Check GitHub branch protection for the current branch

| Flag | Description | Default |
| --- | --- | --- |
| `<BRANCH>` | Branch to inspect (default: current branch) |  |
| `--repo <REPO>` | Repository in owner/repo form |  |
| `--json` | Emit the status as JSON |  |

## `tipple changelog`

Generate a changelog section from git commits

| Flag | Description | Default |
| --- | --- | --- |
| `--from <FROM>` | Start of the commit range (defaults to the latest tag) |  |
| `--to <TO>` | End of the commit range (defaults to HEAD) |  |
| `--date <DATE>` | Release date shown in the heading |  |
| `--include-merges` | Include merge commits |  |
| `--repo-url <REPO_URL>` | Base repository URL for pull request links |  |
| `--write` | Prepend the section to the configured changelog file |  |
| `--output <OUTPUT>` | Prepend the section to this file instead of printing it |  |
| `--json` | Emit the section as JSON |  |

## `tipple semver`

Compare public API between two git refs and suggest a version bump

| Flag | Description | Default |
| --- | --- | --- |
| `--base <BASE>` | Base git ref (defaults to the latest tag) |  |
| `--head <HEAD>` | Head git ref (defaults to HEAD) |  |
| `--json` | Emit the report as JSON |  |

## `tipple release`

Draft a release: bump the version, update the changelog, tag

| Flag | Description | Default |
| --- | --- | --- |
| `--bump <BUMP>` | Version bump: patch, minor, or major (default patch) |  |
| `--date <DATE>` | Release date shown in the heading (defaults to today) |  |
| `--from <FROM>` | Start of the changelog range (defaults to the latest tag) |  |
| `--repo-url <REPO_URL>` | Base repository URL for pull request and compare links |  |
| `--notes-file <NOTES_FILE>` | Write the release notes to this file |  |
| `--apply` | Write the version, changelog, and tag instead of printing the plan |  |
| `--no-commit` | Skip the git commit when applying |  |
| `--no-tag` | Skip creating the git tag when applying |  |
| `--no-changelog` | Leave the changelog file untouched when applying |  |
| `--allow-dirty` | Apply even when the working tree has uncommitted changes |  |
| `--json` | Emit the plan or outcome as JSON |  |

## `tipple usage`

Show usage totals by day, model, and provider

| Flag | Description | Default |
| --- | --- | --- |
| `--days <DAYS>` | Days to include in the daily breakdown | `7` |
| `--json` | Emit usage totals as JSON |  |

## `tipple stats`

Show cost analytics: spend, tokens, and models over time

| Flag | Description | Default |
| --- | --- | --- |
| `--days <DAYS>` | Days to include in the spend and token analytics | `30` |
| `--json` | Emit the analytics as JSON |  |

## `tipple audit`

Audit dependencies for known vulnerabilities (cargo audit, npm audit, pip-audit)

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit the audit result as JSON |  |
| `--fix` | Attempt to fix vulnerabilities automatically (npm audit fix, cargo audit fix) |  |
| `--command <COMMAND>` | Override the dependency audit command |  |

## `tipple health`

Show repository health: tests, coverage, dependencies, issues, and hotspots

| Flag | Description | Default |
| --- | --- | --- |
| `<PATHS>` | Repository paths to inspect (defaults to the current directory) |  |
| `--days <DAYS>` | Days for hotspot and dependency age analysis | `90` |
| `--limit <LIMIT>` | Maximum hotspots to list per repository | `10` |
| `--no-issues` | Skip the open issue query |  |
| `--json` | Emit the health report as JSON |  |
| `--html` | Render a self-contained HTML dashboard |  |

## `tipple dashboard`

Show several workspaces side by side: health, activity, spend, and sessions

| Flag | Description | Default |
| --- | --- | --- |
| `<PATHS>` | Repository paths to show side by side (defaults to the current directory) |  |
| `--days <DAYS>` | Days for hotspot, activity, and dependency age analysis | `90` |
| `--limit <LIMIT>` | Maximum hotspots to list per workspace | `5` |
| `--session-limit <SESSION_LIMIT>` | Maximum sessions to list overall and per workspace | `10` |
| `--no-issues` | Skip the open issue query |  |
| `--json` | Emit the dashboard as JSON |  |
| `--html` | Render a self-contained HTML dashboard |  |

### `tipple dashboard serve`

Serve a local-only web dashboard on 127.0.0.1

| Flag | Description | Default |
| --- | --- | --- |
| `--port <PORT>` | Port to bind on 127.0.0.1 | `8788` |
| `--token <TOKEN>` | Access token (generated per run when omitted) |  |
| `--days <DAYS>` | Days for cost analytics and activity | `30` |
| `--session-limit <SESSION_LIMIT>` | Maximum saved sessions to list and inspect | `10` |
| `--no-issues` | Skip open issue queries in the repo health card |  |
| `--print-url` | Print the dashboard URL and exit without serving |  |

## `tipple upgrades`

Propose dependency upgrades grouped into safe and risky, with changelog and advisory summaries, and apply them

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit upgrade proposals as JSON |  |
| `--apply` | Apply safe upgrades (or all with --all) and run project tests |  |
| `--all` | Include risky major upgrades when applying |  |
| `--package <PACKAGES>` | Only propose or apply this package (repeatable) |  |
| `--timeout <TIMEOUT>` | Command timeout in milliseconds |  |

## `tipple worklog`

Track time per session and task

### `tipple worklog start`

Start a timer for a task

| Flag | Description | Default |
| --- | --- | --- |
| `<TASK>` | Task description |  |
| `--session <SESSION>` | Session id to attribute time to |  |

### `tipple worklog stop`

Stop the running timer and record the entry

### `tipple worklog add`

Log a completed entry without a timer

| Flag | Description | Default |
| --- | --- | --- |
| `<TASK>` | Task description |  |
| `--minutes <MINUTES>` | Duration in minutes |  |
| `--session <SESSION>` | Session id to attribute time to |  |
| `--note <NOTE>` | Optional note |  |

### `tipple worklog list`

List worklog entries

| Flag | Description | Default |
| --- | --- | --- |
| `--session <SESSION>` | Only entries for this session |  |
| `--task <TASK>` | Only entries whose task contains this text |  |
| `--since <SINCE>` | Only entries ended within the last N days |  |
| `--json` | Emit entries as JSON |  |

### `tipple worklog summary`

Show totals by task and session

| Flag | Description | Default |
| --- | --- | --- |
| `--session <SESSION>` | Only entries for this session |  |
| `--task <TASK>` | Only entries whose task contains this text |  |
| `--since <SINCE>` | Only entries ended within the last N days |  |
| `--json` | Emit the summary as JSON |  |

### `tipple worklog status`

Show the running timer

## `tipple memory`

List, add, or remove persistent memory entries

### `tipple memory add`

Add a memory entry

| Flag | Description | Default |
| --- | --- | --- |
| `<TEXT>` | Memory text |  |
| `--project` | Store in project memory instead of global |  |

### `tipple memory remove`

Remove a memory entry by index or text

| Flag | Description | Default |
| --- | --- | --- |
| `<TARGET>` | Entry index from `tipple memory` or its text |  |

## `tipple knowledge`

Add, search, remove, or ingest project knowledge

### `tipple knowledge add`

Add a knowledge entry

| Flag | Description | Default |
| --- | --- | --- |
| `<TEXT>` | Knowledge text |  |
| `--tag <TAG>` | Attach a tag to the entry |  |
| `--source <SOURCE>` | Reference file or URL the fact came from |  |

### `tipple knowledge search`

Search knowledge entries

| Flag | Description | Default |
| --- | --- | --- |
| `<QUERY>` | Search query |  |
| `--limit <LIMIT>` | Maximum number of results | `8` |

### `tipple knowledge remove`

Remove a knowledge entry by id, text, or substring

| Flag | Description | Default |
| --- | --- | --- |
| `<TARGET>` | Entry id, text, or substring |  |

### `tipple knowledge ingest`

Ingest repository docs and notes into knowledge

| Flag | Description | Default |
| --- | --- | --- |
| `--path <PATH>` | Root directory to scan; defaults to the current directory |  |

## `tipple update`

Check for and apply updates

| Flag | Description | Default |
| --- | --- | --- |
| `--check` | Only check for a newer release |  |
| `--channel <CHANNEL>` | Release channel: stable, beta, or nightly (overrides general.update_channel) |  |

## `tipple config`

Show, validate, migrate, set, or unset configuration

### `tipple config list`

List effective config keys with secret values masked

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit machine-readable JSON |  |

### `tipple config get`

Print one effective config value

| Flag | Description | Default |
| --- | --- | --- |
| `<KEY>` | Config key, e.g. providers.openai.api_key |  |

### `tipple config show`

Print the effective config as redacted TOML

### `tipple config diff`

Show effective config values against defaults with the layer that set each one

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit machine-readable JSON |  |

### `tipple config validate`

Validate config values and print issues with key paths

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit machine-readable JSON |  |

### `tipple config migrate`

Upgrade config to the current schema version

### `tipple config set`

Set a scalar config key with validation

| Flag | Description | Default |
| --- | --- | --- |
| `<KEY>` | Config key, e.g. general.model or budget.daily_usd |  |
| `<VALUE>` | New value |  |

### `tipple config unset`

Remove one config key from config.toml

| Flag | Description | Default |
| --- | --- | --- |
| `<KEY>` | Config key to remove, e.g. general.model |  |
| `--json` | Print the result as JSON |  |

### `tipple config profile`

Manage named config profiles

#### `tipple config profile list`

List saved config profiles

#### `tipple config profile show`

Print a profile's config overlay

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Profile name |  |

#### `tipple config profile create`

Create a profile from the current effective config

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Profile name |  |
| `--force` | Overwrite an existing profile |  |

#### `tipple config profile use`

Switch this project to a profile

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Profile name |  |
| `--global` | Set the global default profile instead of the project one |  |

#### `tipple config profile off`

Clear the project or global profile selection

| Flag | Description | Default |
| --- | --- | --- |
| `--global` | Clear the global default profile instead of the project one |  |

#### `tipple config profile delete`

Delete a saved profile

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Profile name |  |

#### `tipple config profile set`

Set a scalar config key inside a profile

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Profile name |  |
| `<KEY>` | Config key, e.g. general.model |  |
| `<VALUE>` | New value |  |

## `tipple mcp`

List, add, remove, or test MCP servers

### `tipple mcp list`

List configured MCP servers

### `tipple mcp add`

Add a stdio or streamable HTTP MCP server

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Server name |  |
| `--url <URL>` | Server URL for streamable HTTP instead of a command |  |
| `--header <KEY=VALUE>` | HTTP header (repeatable) |  |
| `--env <KEY=VALUE>` | Environment variable (repeatable) |  |
| `<COMMAND>` | Server command followed by its arguments |  |

### `tipple mcp remove`

Remove a configured MCP server

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Server name |  |

### `tipple mcp test`

Connect to an MCP server and list its tools

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Server name |  |

### `tipple mcp catalog`

Browse well-known MCP servers

| Flag | Description | Default |
| --- | --- | --- |
| `<QUERY>` | Search text matched against names, descriptions, and tags |  |
| `--json` | Print the catalog as JSON |  |

### `tipple mcp install`

Add a well-known MCP server from the catalog

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Catalog entry name (see `tipple mcp catalog`) |  |
| `--alias <ALIAS>` | Store the server under a different name |  |
| `--env <KEY=VALUE>` | Value for a variable the server needs (repeatable) |  |

## `tipple local`

Inspect or launch a local Ollama or llama.cpp model server

### `tipple local status`

Probe the local model server and show GPU offload settings

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Print the status as JSON |  |

### `tipple local launch`

Start the local server with the configured GPU offload flags

| Flag | Description | Default |
| --- | --- | --- |
| `--dry-run` | Print the server command without starting it |  |

### `tipple local use`

Point the default provider and model at the local server

## `tipple agent`

List or show built-in and user-defined agents

### `tipple agent list`

List built-in and user-defined agents

### `tipple agent show`

Show one agent's metadata and prompt

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Agent name |  |

## `tipple snippets`

List or show prompt snippets

### `tipple snippets list`

List built-in and user-defined prompt snippets

### `tipple snippets show`

Show one snippet's prompt and source

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Snippet name |  |

## `tipple http`

List, show, or run saved HTTP requests

### `tipple http list`

List saved HTTP requests from .tippletree/http-requests/

### `tipple http show`

Show one saved HTTP request

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Saved request name |  |

### `tipple http run`

Send one saved HTTP request

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Saved request name |  |
| `--param <NAME=VALUE>` | Override a saved request parameter |  |
| `--allow-private` | Allow loopback, private, and link-local targets such as a local mock server |  |

### `tipple http mock`

Serve canned responses from a route table for offline runs

| Flag | Description | Default |
| --- | --- | --- |
| `<ROUTES>` | TOML file of [[route]] entries with method, path, status, headers, and body |  |
| `--port <PORT>` | Port to bind on 127.0.0.1 (default: an ephemeral port) |  |

## `tipple doctor`

Diagnose the installation and environment

| Flag | Description | Default |
| --- | --- | --- |
| `--fix` | Repair safe config values and create missing state directories |  |

## `tipple hooks`

Inspect lifecycle hooks

### `tipple hooks list`

List the loaded hooks

### `tipple hooks test`

Run matching hooks against a sample payload

| Flag | Description | Default |
| --- | --- | --- |
| `<EVENT>` | Hook event: session_start, user_prompt_submit, pre_tool_use, post_tool_use, permission_decision, agent_stop |  |
| `--tool <TOOL>` | Tool name used for matchers and payload |  |

## `tipple undo`

List or revert file checkpoints

| Flag | Description | Default |
| --- | --- | --- |
| `--all` | Revert every checkpoint for the session |  |
| `--list` | List checkpoints without reverting anything |  |
| `--session <SESSION>` | Session id (defaults to the most recent session) |  |

## `tipple policy`

Show the merged [policy] layers, diff what they change, or dry-run one action

### `tipple policy check`

Evaluate the configured policy rules for one action and target

| Flag | Description | Default |
| --- | --- | --- |
| `<ACTION>` | Action to evaluate: read, write, exec, or net |  |
| `<TARGET>` | Path for read/write, the command string for exec, or the host for net |  |
| `--cwd <CWD>` | Workspace directory for path normalization (defaults to cwd) |  |
| `--json` | Emit JSON instead of text |  |

### `tipple policy explain`

Explain which policy rule or allowlist entry matches a shell command, or that it would ask

| Flag | Description | Default |
| --- | --- | --- |
| `<COMMAND>` | Shell command line to explain |  |
| `--cwd <CWD>` | Workspace directory for path normalization (defaults to cwd) |  |
| `--json` | Emit JSON instead of text |  |

### `tipple policy simulate`

Simulate a shell command and show whether it is allowed and by which rule or allowlist entry

| Flag | Description | Default |
| --- | --- | --- |
| `<COMMAND>` | Shell command line to simulate |  |
| `--cwd <CWD>` | Workspace directory for path normalization (defaults to cwd) |  |
| `--json` | Emit JSON instead of text |  |

### `tipple policy layers`

Show the org, project, and user policy layers and the merged rule set

| Flag | Description | Default |
| --- | --- | --- |
| `--cwd <CWD>` | Workspace directory used to find .tippletree/policy.toml (defaults to cwd) |  |
| `--json` | Emit JSON instead of text |  |

### `tipple policy diff`

Dry-run what the org and project policy layers would change

| Flag | Description | Default |
| --- | --- | --- |
| `--cwd <CWD>` | Workspace directory used to find .tippletree/policy.toml (defaults to cwd) |  |
| `--json` | Emit JSON instead of text |  |

## `tipple undo-tree`

List, diff, and restore workspace files to any earlier turn

| Flag | Description | Default |
| --- | --- | --- |
| `--session <SESSION>` | Session id (defaults to the most recent session) |  |

### `tipple undo-tree list`

List workspace turns captured for this session

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit JSON instead of text |  |

### `tipple undo-tree capture`

Capture the workspace as a new turn

| Flag | Description | Default |
| --- | --- | --- |
| `<LABEL>` | Label for the turn | `manual checkpoint` |
| `--cwd <CWD>` | Workspace directory (defaults to cwd) |  |

### `tipple undo-tree diff`

Show the files a turn changed, or a line diff for one file

| Flag | Description | Default |
| --- | --- | --- |
| `--turn <TURN>` | Turn to inspect |  |
| `--path <PATH>` | Limit the diff to a single file path |  |
| `--json` | Emit JSON instead of text |  |

### `tipple undo-tree restore`

Restore one file or the whole tree to an earlier turn

| Flag | Description | Default |
| --- | --- | --- |
| `--turn <TURN>` | Turn to restore |  |
| `--path <PATH>` | Restore only this file path |  |
| `--force` | Overwrite files that changed since the last checkpoint |  |
| `--cwd <CWD>` | Workspace directory (defaults to cwd) |  |
| `--json` | Emit JSON instead of text |  |

## `tipple rewind`

List session turns or rewind the workspace and conversation to an earlier turn

| Flag | Description | Default |
| --- | --- | --- |
| `--session <SESSION>` | Session id (defaults to the most recent session) |  |
| `--list` | List turns without rewinding anything |  |
| `--turn <TURN>` | Turn to rewind to: keeps this turn and drops later ones (0 drops every turn) |  |
| `--no-files` | Leave workspace files untouched and only rewind the conversation |  |

## `tipple revert`

List session messages or revert the conversation and workspace files to an earlier message

| Flag | Description | Default |
| --- | --- | --- |
| `--session <SESSION>` | Session id (defaults to the most recent session) |  |
| `--list` | List messages without reverting anything |  |
| `--message <MESSAGE>` | Message to revert to: keeps this message and drops later ones (0 drops every message) |  |
| `--no-files` | Leave workspace files untouched and only revert the conversation |  |

## `tipple snapshot`

Create, list, restore, or delete workspace snapshots

### `tipple snapshot list`

List workspace snapshots

### `tipple snapshot create`

Snapshot a workspace directory

| Flag | Description | Default |
| --- | --- | --- |
| `<LABEL>` | Label for the snapshot | `manual snapshot` |
| `--cwd <CWD>` | Workspace directory to snapshot (defaults to cwd) |  |

### `tipple snapshot restore`

Restore a workspace directory to a snapshot

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Snapshot id |  |
| `--cwd <CWD>` | Workspace directory to restore (defaults to cwd) |  |

### `tipple snapshot delete`

Delete a snapshot

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Snapshot id |  |

## `tipple preview`

Start and manage live preview dev servers

### `tipple preview list`

List live previews

### `tipple preview start`

Start a dev server preview and print its URL

| Flag | Description | Default |
| --- | --- | --- |
| `<COMMAND>` | Dev server command to run |  |
| `--port <PORT>` | Port the server listens on (detected from output when omitted) |  |
| `--name <NAME>` | Optional preview name |  |
| `--cwd <CWD>` | Working directory (defaults to cwd) |  |
| `--timeout <TIMEOUT>` | Seconds to wait for the server to listen | `20` |

### `tipple preview stop`

Stop a preview

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Preview id |  |

### `tipple preview output`

Show recent output from a preview server

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Preview id |  |
| `--lines <LINES>` | Lines of output | `40` |

## `tipple bisect`

Bisect git history to find the commit that introduced a failure

| Flag | Description | Default |
| --- | --- | --- |
| `--test <CMD>` | Shell command that exits non-zero on the failing commit |  |
| `--good <GOOD>` | Known good revision (auto-searched when omitted) |  |
| `--bad <BAD>` | Known bad revision (defaults to HEAD) |  |
| `--max-steps <MAX_STEPS>` | Maximum commits tested (default 20) |  |
| `--timeout-ms <TIMEOUT_MS>` | Per-commit test timeout in milliseconds (default 120000) |  |
| `--json` | Print the bisect result as JSON |  |

## `tipple skills`

List, show, install, remove, or update skills

### `tipple skills list`

List loaded skills

### `tipple skills show`

Print a skill's resolved instructions

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Skill name |  |

### `tipple skills add`

Install skills from a git repository

| Flag | Description | Default |
| --- | --- | --- |
| `<URL>` | Git repository URL |  |
| `--ref <REF>` | Branch, tag, or ref to install |  |
| `--force` | Replace an existing skill with the same name |  |

### `tipple skills remove`

Remove a skill from the config skills directory

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Skill name |  |

### `tipple skills update`

Update installed skills to the latest commits

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Skill name (all installed skills when omitted) |  |

## `tipple plugins`

List, install, remove, enable, or disable plugins

### `tipple plugins list`

List installed plugins

### `tipple plugins add`

Install a plugin from a git repository

| Flag | Description | Default |
| --- | --- | --- |
| `<URL>` | Git repository URL |  |
| `--ref <REF>` | Branch, tag, or ref to install |  |
| `--force` | Replace an existing plugin with the same name |  |

### `tipple plugins remove`

Remove an installed plugin

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Plugin name |  |

### `tipple plugins enable`

Enable an installed plugin

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Plugin name |  |

### `tipple plugins disable`

Disable an installed plugin without removing it

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Plugin name |  |

### `tipple plugins search`

Search the plugin marketplace index

| Flag | Description | Default |
| --- | --- | --- |
| `<QUERY>` | Search text matched against names, descriptions, authors, and tags |  |
| `--index <INDEX>` | Marketplace index path or URL (overrides [marketplace] index) |  |
| `--json` | Print the matching entries as JSON |  |

### `tipple plugins verify`

Verify marketplace index signatures

| Flag | Description | Default |
| --- | --- | --- |
| `--index <INDEX>` | Marketplace index path or URL (overrides [marketplace] index) |  |
| `--public-key <PUBLIC_KEY>` | Ed25519 public key in hex (overrides [marketplace] public_key) |  |
| `--json` | Print the verification result as JSON |  |

### `tipple plugins update`

Update installed plugins from the marketplace index

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Installed plugin to update (all installed plugins when omitted) |  |
| `--index <INDEX>` | Marketplace index path or URL (overrides [marketplace] index) |  |
| `--json` | Print the results as JSON |  |

### `tipple plugins validate`

Validate a plugin directory before publishing it

| Flag | Description | Default |
| --- | --- | --- |
| `<DIR>` | Plugin directory holding .tipple-plugin.toml |  |
| `--json` | Print the result as JSON |  |

### `tipple plugins pack`

Pack a plugin directory into a .tar.gz archive with its sha256

| Flag | Description | Default |
| --- | --- | --- |
| `<DIR>` | Plugin directory holding .tipple-plugin.toml |  |
| `--output <FILE>` | Archive path (defaults to <name>-<version>.tar.gz) |  |
| `--json` | Print the archive path and sha256 as JSON |  |

### `tipple plugins install`

Install a plugin from the marketplace index

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Marketplace entry name |  |
| `--index <INDEX>` | Marketplace index path or URL (overrides [marketplace] index) |  |
| `--force` | Replace an existing plugin with the same name |  |
| `--json` | Print the installed plugin as JSON |  |

## `tipple mock`

Serve canned HTTP responses from a route table

### `tipple mock check`

Validate a mock route table

| Flag | Description | Default |
| --- | --- | --- |
| `<ROUTES>` | Route table file (defaults to .tippletree/mock-routes.toml) |  |
| `--json` | Print the routes as JSON |  |

### `tipple mock serve`

Serve the routes over HTTP until interrupted

| Flag | Description | Default |
| --- | --- | --- |
| `<ROUTES>` | Route table file (defaults to .tippletree/mock-routes.toml) |  |
| `--host <HOST>` | Address to bind | `127.0.0.1` |
| `--port <PORT>` | Port to bind (0 picks a free port) | `8080` |
| `--quiet` | Do not log requests |  |

## `tipple eval`

List and run eval suites for regression testing

### `tipple eval suites`

List built-in and project eval suites

### `tipple eval run`

Run an eval suite and grade its cases

| Flag | Description | Default |
| --- | --- | --- |
| `<SUITE>` | Suite name or path to a suite TOML file |  |
| `--model <MODEL>` | Model to evaluate |  |
| `--provider <PROVIDER>` | Provider to evaluate |  |
| `--filter <FILTER>` | Only run cases whose name contains this text |  |
| `--json` | Emit results as JSON |  |

## `tipple remote`

Run commands in Docker, devcontainer, or SSH targets

### `tipple remote status`

Show the configured remote target and available programs

| Flag | Description | Default |
| --- | --- | --- |
| `--cwd <CWD>` | Workspace directory (defaults to the working directory) |  |
| `--json` | Emit the status as JSON |  |

### `tipple remote run`

Run a shell command on the configured remote target

| Flag | Description | Default |
| --- | --- | --- |
| `--target <TARGET>` | Target override: local, docker, devcontainer, or ssh |  |
| `--cwd <CWD>` | Working directory on the host workspace |  |
| `--timeout-ms <TIMEOUT_MS>` | Timeout in milliseconds |  |
| `--json` | Emit the run result as JSON |  |
| `<COMMAND>` | Command to run |  |

### `tipple remote sync`

Sync the workspace to the SSH remote root with rsync

| Flag | Description | Default |
| --- | --- | --- |
| `--cwd <CWD>` | Workspace directory (defaults to the working directory) |  |
| `--json` | Emit the sync result as JSON |  |

### `tipple remote copy`

Copy files to or from the SSH host with scp

| Flag | Description | Default |
| --- | --- | --- |
| `--cwd <CWD>` | Workspace directory (defaults to the working directory) |  |
| `--timeout-ms <TIMEOUT_MS>` | Timeout in milliseconds |  |
| `--from` | Copy from the remote host to the local path |  |
| `--json` | Emit the copy result as JSON |  |
| `<SOURCE>` | Source path (remote path with --from) |  |
| `<DESTINATION>` | Destination path (local path with --from) |  |

## `tipple bench`

Benchmark models on your repo's eval tasks and pick a route per role

### `tipple bench run`

Score candidate model routes on an eval suite

| Flag | Description | Default |
| --- | --- | --- |
| `<SUITE>` | Eval suite name or path | `core` |
| `--models <ROUTES>` | Comma-separated provider/model routes to score |  |
| `--role <ROLE>` | Role the winning route is meant for |  |
| `--filter <FILTER>` | Run only cases whose name contains this text |  |
| `--json` | Print the run as JSON |  |
| `--no-save` | Do not save the run under the state directory |  |
| `--apply` | Write the winning route into [roles] for --role |  |

### `tipple bench report`

Show a saved benchmark run

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Run id (defaults to the newest) |  |
| `--json` | Print the run as JSON |  |

### `tipple bench pick`

Pick the best route per role from a benchmark run

| Flag | Description | Default |
| --- | --- | --- |
| `--role <ROLE>` | Role to route (defaults to the role recorded on the run) |  |
| `--run <RUN>` | Run id (defaults to the newest) |  |
| `--apply` | Write the winning route into [roles] |  |
| `--json` | Print the pick as JSON |  |

## `tipple perf`

Time hot paths against a stored baseline and profile the hottest functions

### `tipple perf run`

Time hot-path workloads and compare against a stored baseline

| Flag | Description | Default |
| --- | --- | --- |
| `--iterations <ITERATIONS>` | Iterations per workload | `200` |
| `--filter <FILTER>` | Run only workloads whose name contains this text |  |
| `--baseline <BASELINE>` | Baseline label to compare against | `main` |
| `--save-baseline <LABEL>` | Save this run as a baseline under this label |  |
| `--threshold <THRESHOLD>` | Fail when a workload regresses by more than this percent | `10` |
| `--json` | Print the run and comparison as JSON |  |

### `tipple perf sample`

Name the hottest functions of a run via perf or a timing wrapper

| Flag | Description | Default |
| --- | --- | --- |
| `--iterations <ITERATIONS>` | Iterations per workload for the timing wrapper | `200` |
| `--top <TOP>` | Maximum functions to report | `8` |
| `--json` | Print the profile as JSON |  |
| `<COMMAND>` | Command to profile; omit for the built-in workloads |  |

### `tipple perf list`

List stored performance baselines

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Print the baseline list as JSON |  |

## `tipple search`

Search code semantically with a local index

| Flag | Description | Default |
| --- | --- | --- |
| `<QUERY>` | Query text |  |
| `--semantic` | Run semantic search over the local index (default; kept for compatibility) |  |
| `--rebuild` | Rebuild the semantic index from scratch |  |
| `--cwd <CWD>` | Directory to search (defaults to the working directory) |  |
| `--limit <LIMIT>` | Maximum number of results |  |
| `--json` | Emit results as JSON |  |

## `tipple code-search`

Search the tree-sitter symbol and content index

| Flag | Description | Default |
| --- | --- | --- |
| `<QUERY>` | Query text |  |
| `--rebuild` | Rebuild the index from scratch |  |
| `--cwd <CWD>` | Directory to search (defaults to the working directory) |  |
| `--limit <LIMIT>` | Maximum number of results |  |
| `--json` | Emit results as JSON |  |

## `tipple themes`

List built-in and custom themes

### `tipple themes list`

List built-in and custom themes and mark the active one

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Print themes as JSON |  |

## `tipple git`

Run git commands in the workspace

| Flag | Description | Default |
| --- | --- | --- |
| `<ARGS>` | Arguments passed to git |  |

## `tipple jobs`

List, show, follow, wait for, or kill background jobs

### `tipple jobs list`

List background jobs

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit the jobs as JSON |  |

### `tipple jobs show`

Show one job's details and output tail

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Job id |  |
| `--tail <TAIL>` | Output lines to show | `30` |
| `--json` | Emit the job and output tail as JSON |  |

### `tipple jobs attach`

Follow a job's output until it finishes

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Job id |  |
| `--lines <LINES>` | Output lines to show before following | `20` |

### `tipple jobs kill`

Stop a running background job

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Job id |  |

### `tipple jobs wait`

Wait for a background job to finish

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Job id |  |
| `--timeout <TIMEOUT>` | Seconds to wait before giving up | `60` |
| `--json` | Emit the job as JSON |  |

### `tipple jobs logs`

Follow a job's log like tail -f, handling rotation

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Job id |  |
| `--lines <LINES>` | Lines to print before following | `10` |

### `tipple jobs watch`

Wait for running jobs to finish and report each completion

| Flag | Description | Default |
| --- | --- | --- |
| `--interval-ms <INTERVAL_MS>` | Poll interval in milliseconds | `1000` |
| `--notify` | Emit a terminal notification for each finished job |  |
| `--once` | Report current state and return without waiting |  |

## `tipple map`

Map the repository: ranked files with their symbols and dependencies

| Flag | Description | Default |
| --- | --- | --- |
| `<PATH>` | Subdirectory to map (defaults to the whole workspace) |  |
| `--limit <LIMIT>` | Maximum files to show | `30` |
| `--symbols <SYMBOLS>` | Maximum symbols per file | `8` |
| `--json` | Emit the map as JSON |  |

## `tipple audit-log`

Read the tool-call audit log

| Flag | Description | Default |
| --- | --- | --- |
| `--tail <TAIL>` | Maximum entries to show | `20` |
| `--json` | Emit raw entries as JSON |  |
| `--tool <TOOL>` | Only show entries for one tool |  |
| `--verify` | Check the hash chain and report broken records |  |
| `--export <EXPORT>` | Write the chained log as JSONL to a file, or - for stdout |  |

### `tipple audit-log search`

Search audit entries by tool and time

| Flag | Description | Default |
| --- | --- | --- |
| `--tail <TAIL>` | Maximum entries to show | `20` |
| `--json` | Emit matching entries as JSON |  |
| `--tool <TOOL>` | Only show entries for one tool |  |
| `--since <SINCE>` | Only show entries at or after this time (unix seconds, unix milliseconds, or a span like 30m, 2h, 7d) |  |
| `--until <UNTIL>` | Only show entries at or before this time (unix seconds, unix milliseconds, or a span like 30m, 2h, 7d) |  |

## `tipple watch`

Re-run a failing command and auto-fix until it passes

| Flag | Description | Default |
| --- | --- | --- |
| `<COMMAND>` | Command to run and re-run until it passes |  |
| `--max-attempts <MAX_ATTEMPTS>` | Maximum attempts | `3` |
| `--timeout-secs <TIMEOUT_SECS>` | Per-attempt timeout in seconds | `600` |
| `--fix <CMD>` | Shell command that fixes the failure instead of the agent |  |
| `--no-agent` | Do not run the agent to fix failures |  |
| `--rerun` | Watch workspace files and re-run the command on changes |  |
| `--debounce-ms <DEBOUNCE_MS>` | Debounce window in milliseconds before rerunning | `300` |
| `--poll-ms <POLL_MS>` | Filesystem poll interval in milliseconds | `250` |
| `--max-runs <MAX_RUNS>` | Stop after this many runs (0 = unlimited) | `0` |
| `--clear` | Clear the screen before each run |  |
| `--notify` | Send a terminal notification when a run or the watch finishes |  |

## `tipple swarm`

Shared task board and merge queue for parallel agents

### `tipple swarm board`

Show the shared task board

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit the board as JSON |  |

### `tipple swarm add`

Add a task to the shared board

| Flag | Description | Default |
| --- | --- | --- |
| `<TITLE>` | Task title |  |
| `--description <DESCRIPTION>` | Task description |  |
| `--owner <OWNER>` | Agent claiming the task immediately |  |
| `--branch <BRANCH>` | Branch the task is worked on |  |

### `tipple swarm claim`

Claim a board task

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Board task id |  |
| `--owner <OWNER>` | Agent claiming the task |  |
| `--force` | Reassign a task claimed by another agent |  |

### `tipple swarm done`

Mark a board task done

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Board task id |  |
| `--notes <NOTES>` | Completion note |  |

### `tipple swarm release`

Release a board task back to open

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Board task id |  |

### `tipple swarm next`

Show the next open board task

### `tipple swarm queue`

Show the merge queue

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit the queue as JSON |  |

### `tipple swarm push`

Add a branch to the merge queue

| Flag | Description | Default |
| --- | --- | --- |
| `<BRANCH>` | Branch to merge |  |
| `--task <TASK>` | Board task the branch finishes |  |
| `--owner <OWNER>` | Agent that produced the branch |  |

### `tipple swarm merge`

Merge queued branches into the current branch

| Flag | Description | Default |
| --- | --- | --- |
| `--once` | Merge at most one queued branch |  |

### `tipple swarm cancel`

Cancel a queued branch

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Queue item id |  |

## `tipple impact`

Map changed files to the tests likely to be affected

| Flag | Description | Default |
| --- | --- | --- |
| `<FILES>` | Changed files to map (defaults to working-tree changes from git) |  |
| `--json` | Emit the impact report as JSON |  |

## `tipple hotspots`

Rank files by churn times complexity from git history

| Flag | Description | Default |
| --- | --- | --- |
| `<PATH>` | Subdirectory to analyse (defaults to the whole workspace) |  |
| `--days <DAYS>` | History window in days | `90` |
| `--limit <LIMIT>` | Maximum hotspots to show | `20` |
| `--json` | Emit the report as JSON |  |

## `tipple failure-log`

Map a stack trace or CI log back to source files and likely culprits

| Flag | Description | Default |
| --- | --- | --- |
| `<FILE>` | Log file to analyze (omit or use - for stdin) |  |
| `--context <CONTEXT>` | Lines of source context around each frame | `3` |
| `--top <TOP>` | Maximum culprits to rank | `3` |
| `--json` | Emit the report as JSON |  |

## `tipple crash-report`

Show, locate, or list the local crash reports written on panic

| Flag | Description | Default |
| --- | --- | --- |
| `--path` | Print the path of the last crash report instead of its contents |  |
| `--list` | List recent crash reports newest first instead of printing one |  |
| `--limit <LIMIT>` | How many reports --list shows | `5` |
| `--json` | Emit the report or the listing as JSON |  |

## `tipple safeguard`

Inspect the safeguard policy, check text, and read its audit log

### `tipple safeguard status`

Show safeguard mode, exempt hosts, and audit log summary

### `tipple safeguard check`

Check a command or prompt against the safeguard policy

| Flag | Description | Default |
| --- | --- | --- |
| `<TEXT>` | Text to classify |  |
| `--prompt` | Check as a user prompt instead of a shell command |  |
| `--injection` | Scan untrusted text (repo, issue, or web content) for prompt injection |  |
| `--json` | Emit the decision as JSON |  |

### `tipple safeguard log`

Show the safeguard audit log

| Flag | Description | Default |
| --- | --- | --- |
| `--tail <TAIL>` | Maximum entries to show | `20` |
| `--json` | Emit raw JSON lines |  |

### `tipple safeguard egress`

Classify outbound data transfers against the egress policy

#### `tipple safeguard egress check`

Check a shell command or URL for an outbound data transfer

| Flag | Description | Default |
| --- | --- | --- |
| `<COMMAND>` | Shell command to classify |  |
| `--url <URL>` | Classify a URL fetch instead of a shell command |  |
| `--json` | Emit the decision as JSON |  |

## `tipple team`

List and inspect configured agent teams

### `tipple team list`

List configured agent teams and their members

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit the roster as JSON |  |

### `tipple team show`

Show one agent team in detail

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Team name |  |

## `tipple env`

List, show, or run environment recipes from .tippletree/env.md

### `tipple env list`

List environment recipes from .tippletree/env.md

### `tipple env show`

Show one environment recipe

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Recipe name |  |

### `tipple env run`

Run one environment recipe in the workspace

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Recipe name |  |
| `--dry-run` | Print the commands without running them |  |

## `tipple container`

Inspect the per-repository container environment and run commands inside it

### `tipple container status`

Show the repository container environment and runtime availability

| Flag | Description | Default |
| --- | --- | --- |
| `--cwd <CWD>` | Workspace directory (defaults to the working directory) |  |
| `--json` | Emit the status as JSON |  |

### `tipple container run`

Run a command inside a task container for this repository

| Flag | Description | Default |
| --- | --- | --- |
| `--cwd <CWD>` | Workspace directory (defaults to the working directory) |  |
| `--timeout-ms <TIMEOUT_MS>` | Timeout in milliseconds |  |
| `--json` | Emit the run result as JSON |  |
| `<COMMAND>` | Command to run |  |

## `tipple telemetry`

Inspect or clear local telemetry events

### `tipple telemetry status`

Show local telemetry status and recent event counts

### `tipple telemetry summary`

Summarize local telemetry events

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit the summary as JSON |  |

### `tipple telemetry clear`

Delete recorded local telemetry events

## `tipple bug`

Create a redacted diagnostic bug bundle

### `tipple bug bundle`

Write a redacted diagnostic bundle archive

| Flag | Description | Default |
| --- | --- | --- |
| `--out <OUT>` | Output archive path (default: <state dir>/bug-bundle.tar.gz) |  |

## `tipple attach`

Attach to a running session from another terminal

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id (omit to list live sessions) |  |
| `--url <URL>` | Web server URL for the session (defaults to the live registry) |  |
| `--token <TOKEN>` | Web server token (defaults to the live registry) |  |
| `--label <LABEL>` | Client label shown in the transcript | `attach` |

## `tipple review`

Run the second-opinion review gate on the working-tree diff

| Flag | Description | Default |
| --- | --- | --- |
| `--diff` | Run the second-opinion review gate on the working-tree diff |  |
| `--override-reason <REASON>` | Override blocking findings with a logged reason |  |
| `--bots` | Run the multi-bot review fan-out over the working-tree diff |  |
| `--bot <NAME>` | Limit the fan-out to the named review bots (repeatable) |  |
| `--json` | Print the merged review bot report as JSON |  |
| `--pr <NUMBER>` | Post the merged findings as inline comments on a pull request |  |

## `tipple checklist`

Show the repository review checklist from .tipple/review.md

| Flag | Description | Default |
| --- | --- | --- |
| `<PATH>` | Repository directory (defaults to the current directory) |  |
| `--json` | Print the checklist as JSON |  |

## `tipple db`

Inspect databases, run read-only queries, and draft migrations

### `tipple db list`

List configured database connections with redacted targets

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Print the connections as JSON |  |

### `tipple db introspect`

Show tables, columns, and indexes for a database connection

| Flag | Description | Default |
| --- | --- | --- |
| `<TARGET>` | Connection name from [databases] or a sqlite/postgres URL |  |
| `--json` | Print the schema as JSON |  |

### `tipple db query`

Run a read-only SQL query with a row limit

| Flag | Description | Default |
| --- | --- | --- |
| `<TARGET>` | Connection name from [databases] or a sqlite/postgres URL |  |
| `<SQL>` | SQL statement to run |  |
| `--max-rows <MAX_ROWS>` | Maximum rows to return (max 5000) | `200` |
| `--format <FORMAT>` | Row format: table, json, or csv | `table` |
| `--write` | Allow modifying statements (needs a read-write connection) |  |
| `--timeout-ms <TIMEOUT_MS>` | Query timeout in milliseconds (max 300000) | `30000` |

### `tipple db migrate`

Draft or apply a migration from a desired schema file

| Flag | Description | Default |
| --- | --- | --- |
| `<TARGET>` | Connection name from [databases] or a sqlite/postgres URL |  |
| `--schema <FILE>` | Desired schema SQL file |  |
| `--apply` | Execute the drafted statements |  |
| `--json` | Print the plan as JSON |  |

## `tipple approvals`

Summarize recorded approvals and suggest policy rules from repeated ones

| Flag | Description | Default |
| --- | --- | --- |
| `--threshold <THRESHOLD>` | Minimum approvals of the same tool and pattern before suggesting a rule | `3` |
| `--apply` | Write the suggested rules into the config |  |
| `--json` | Print the telemetry summary and suggestions as JSON |  |
| `--clear` | Delete the recorded approvals log |  |

## `tipple fix-last`

Explain the last failed shell command and propose a corrected command

| Flag | Description | Default |
| --- | --- | --- |
| `--dry-run` | Print the recorded failure and prompt without calling a model |  |
| `--run` | Run the suggested corrected command in the recorded directory |  |
| `--json` | Emit the explanation and suggestion as JSON |  |
| `-m, --model <MODEL>` | Model to use |  |
| `--provider <PROVIDER>` | Provider to use |  |

## `tipple record-last`

Record a failed shell command for `tipple fix-last`

| Flag | Description | Default |
| --- | --- | --- |
| `--exit-code <EXIT_CODE>` | Exit status of the failed command |  |
| `--output <OUTPUT>` | Captured output of the failed command |  |
| `--cwd <CWD>` | Directory the command ran in |  |
| `<COMMAND>` | Failed command and its arguments, after -- |  |

## `tipple shell-hook`

Print the shell hook that records failed commands for `tipple fix-last`

| Flag | Description | Default |
| --- | --- | --- |
| `<SHELL>` | Shell to print the hook for: bash, zsh, or fish |  |

## `tipple explain`

Explain the repository layout, languages, entry points, and build/test commands

| Flag | Description | Default |
| --- | --- | --- |
| `<PATH>` | Repository directory (defaults to the current directory) |  |
| `--ask <ASK>` | Ask the agent a question grounded in the repository overview |  |
| `--json` | Print the overview as JSON |  |
| `-m, --model <MODEL>` | Model to use with --ask |  |
| `--provider <PROVIDER>` | Provider to use with --ask |  |

## `tipple test`

Run the tests that cover changed files, or loop on coverage gaps

### `tipple test affected`

Run only the tests that cover the changed files

| Flag | Description | Default |
| --- | --- | --- |
| `--base <REF>` | Compare against this git ref instead of the working tree |  |
| `--dry-run` | Print the selected test targets without running them |  |
| `--json` | Print the selection and results as JSON |  |
| `--test-command <COMMAND>` | Override the test command |  |

### `tipple test loop`

Report uncovered branches in the edited files and loop until covered

| Flag | Description | Default |
| --- | --- | --- |
| `--base <REF>` | Compare against this git ref instead of the working tree |  |
| `--target <PCT>` | Stop once overall line coverage reaches this percentage |  |
| `--max-iterations <N>` | Maximum loop iterations (default 3) |  |
| `--file <PATH>` | Files to report gaps for (repeatable, default: changed files) |  |
| `--coverage-command <COMMAND>` | Override the coverage command |  |
| `--no-agent` | Report uncovered branches without running the test agent |  |
| `--json` | Print the loop report as JSON |  |
| `-m, --model <MODEL>` | Model to use for the test agent |  |
| `--provider <PROVIDER>` | Provider to use for the test agent |  |

## `tipple testgen`

Write tests for the least-covered code using coverage gaps

| Flag | Description | Default |
| --- | --- | --- |
| `<PATHS>` | Only consider files whose path contains one of these substrings |  |
| `--top <N>` | How many lowest-coverage files to target (default 5) |  |
| `--target <PCT>` | Fail when line coverage stays below this percentage |  |
| `--dry-run` | Print the coverage gap plan and prompt without calling a model |  |
| `--no-verify` | Skip the post-run coverage check |  |
| `-m, --model <MODEL>` | Model to use |  |
| `--provider <PROVIDER>` | Provider to use |  |
| `--max-turns <MAX_TURNS>` | Maximum agent turns |  |

## `tipple serve`

Start the JSON-RPC app-server on stdin/stdout

| Flag | Description | Default |
| --- | --- | --- |
| `--model <MODEL>` | Default model for new sessions |  |
| `--provider <PROVIDER>` | Default provider for new sessions |  |
| `--web` | Serve the embedded browser UI over HTTP instead of stdio JSON-RPC |  |
| `--host <HOST>` | Bind address for --web (use 0.0.0.0 only on trusted networks) | `127.0.0.1` |
| `--port <PORT>` | Port for --web (0 picks a free port) | `8787` |
| `--token <TOKEN>` | Use a fixed web access token instead of generating one |  |

## `tipple keys`

List or set TUI keybindings

### `tipple keys list`

List every keybinding action with its chord

### `tipple keys set`

Set a keybinding action chord in config

| Flag | Description | Default |
| --- | --- | --- |
| `<ACTION>` | Action name |  |
| `<CHORD>` | Key chord, e.g. ctrl+p or ctrl+shift+f |  |

### `tipple keys preset`

List or apply a keybinding preset (vim, emacs, chrome, default)

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Preset name, or `list` (default) |  |

## `tipple alias`

List, set, or remove command aliases

### `tipple alias list`

List aliases defined in config

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit JSON |  |

### `tipple alias set`

Define or replace an alias

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Alias name |  |
| `<COMMAND>` | Command line the alias expands to |  |

### `tipple alias rm`

Remove an alias

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Alias name |  |

## `tipple artifacts`

Write brand-styled diagram, report, changelog, and PDF artifacts

| Flag | Description | Default |
| --- | --- | --- |
| `--out <OUT>` | Output directory (default: dist/artifacts) |  |
| `--from <FROM>` | Start of the changelog range (defaults to the latest tag) |  |
| `--json` | Emit the artifact list as JSON |  |

## `tipple docs`

Generate the reference docs and check them for drift

### `tipple docs generate`

Write the generated reference docs into the docs directory

| Flag | Description | Default |
| --- | --- | --- |
| `--dir <DIR>` | Documentation directory to write into | `docs` |
| `--check` | Report stale reference docs and exit 1 instead of writing them |  |

### `tipple docs check`

Report stale reference docs, broken links, and undocumented or unknown commands

| Flag | Description | Default |
| --- | --- | --- |
| `--dir <DIR>` | Documentation directory to check | `docs` |
| `--json` | Emit the report as JSON |  |

### `tipple docs list`

List the generated reference documents

### `tipple docs site`

Build a static HTML docs site from the markdown docs

| Flag | Description | Default |
| --- | --- | --- |
| `--dir <DIR>` | Documentation directory to read | `docs` |
| `--out <OUT>` | Directory to write the HTML site into | `site` |

## `tipple codemod`

List and run tree-sitter migration recipes

### `tipple codemod list`

List the built-in migration recipes

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Print recipes as JSON |  |

### `tipple codemod run`

Run a migration recipe, printing a diff unless --apply is passed

| Flag | Description | Default |
| --- | --- | --- |
| `<RECIPE>` | Recipe id to run |  |
| `--dir <DIR>` | Directory to rewrite | `.` |
| `--glob <GLOB>` | Only consider files matching this glob |  |
| `--arg <KEY=VALUE>` | Recipe argument such as from=old_name or to=new_name |  |
| `--apply` | Write the rewritten files instead of only showing a diff |  |
| `--json` | Print the result as JSON |  |

## `tipple notify`

Send a desktop terminal notification with an optional bell

| Flag | Description | Default |
| --- | --- | --- |
| `--title <TITLE>` | Notification title (default Tipple) |  |
| `<MESSAGE>` | Notification body |  |
| `--no-bell` | Skip the terminal bell |  |

## `tipple sync`

Sync settings and sessions across machines through a git remote

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit the sync summary as JSON |  |

### `tipple sync run`

Pull then push settings and sessions (default)

### `tipple sync status`

Show the sync remote, branch, and pending changes

### `tipple sync pull`

Fetch the sync repository and apply remote changes

### `tipple sync push`

Send local settings and sessions to the sync repository

### `tipple sync remote`

Set the git remote used for sync

| Flag | Description | Default |
| --- | --- | --- |
| `<URL>` | Git URL of the settings and session sync repository |  |

### `tipple sync serve`

Serve a sync hub that stores records for other machines

| Flag | Description | Default |
| --- | --- | --- |
| `--port <PORT>` | Port to listen on | `8787` |
| `--token <TOKEN>` | Bearer token clients must present (or TIPPLETREE_SYNC_TOKEN) |  |
| `--storage <STORAGE>` | Directory that stores hub workspaces |  |

### `tipple sync connect`

Point this machine at a sync hub

| Flag | Description | Default |
| --- | --- | --- |
| `<URL>` | Hub URL, e.g. http://host:8787 |  |
| `<TOKEN>` | Bearer token for the hub |  |
| `--workspace <WORKSPACE>` | Workspace name to sync with (default: default) |  |

### `tipple sync upload`

Upload local settings and sessions to the sync hub

### `tipple sync download`

Download settings and sessions from the sync hub

### `tipple sync records`

List the sync hub's records with their versions

### `tipple sync conflicts`

List the sync hub's conflict history

## `tipple workspace`

Create and use a shared team workspace for sessions, memory, and permissions

### `tipple workspace init`

Create a team workspace and point the config at it

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Workspace name |  |
| `--dir <DIR>` | Directory to use instead of the default state folder |  |

### `tipple workspace status`

Show the team workspace and what it shares

### `tipple workspace share`

Copy a local session into the team workspace

| Flag | Description | Default |
| --- | --- | --- |
| `<SESSION>` | Session id |  |

### `tipple workspace sessions`

List sessions shared in the team workspace

| Flag | Description | Default |
| --- | --- | --- |
| `--import` | Import the shared sessions into the local session store |  |

### `tipple workspace memory`

List or add shared memory entries

| Flag | Description | Default |
| --- | --- | --- |
| `--add <ADD>` | Add a shared memory entry |  |

### `tipple workspace permissions`

Show or set the shared tool permissions

| Flag | Description | Default |
| --- | --- | --- |
| `<TOOL>` | Tool name, or `default` for the fallback permission |  |
| `<LEVEL>` | Permission level: allow, ask, or deny |  |

### `tipple workspace apply`

Import shared sessions, memory, and permissions into this machine

### `tipple workspace members`

List workspace members and their roles

#### `tipple workspace members add`

Add a member with a role

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Member name |  |
| `<ROLE>` | Role: owner, editor, or viewer |  |

#### `tipple workspace members set`

Change a member's role

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Member name |  |
| `<ROLE>` | Role: owner, editor, or viewer |  |

#### `tipple workspace members remove`

Remove a member

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Member name |  |

## `tipple tools`

List, validate, or scaffold TOML-defined custom tools

### `tipple tools list`

List custom tools from config and tool files

| Flag | Description | Default |
| --- | --- | --- |
| `--json` | Emit the tool list as JSON |  |

### `tipple tools validate`

Validate one tool file, or every discovered tool file

| Flag | Description | Default |
| --- | --- | --- |
| `<PATH>` | Tool file to validate |  |

### `tipple tools new`

Write a template tool file into .tippletree/tools

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Tool name |  |
| `--dir <DIR>` | Directory to write into instead of .tippletree/tools |  |

## `tipple multi`

Run one prompt across several repositories with linked pull requests

| Flag | Description | Default |
| --- | --- | --- |
| `<PROMPT>` | Prompt sent to every repository |  |
| `--repo <REPOS>` | Manifest repository name or directory (repeatable; defaults to the manifest repos, then [multi_repo] repos) |  |
| `--no-pr` | Do not open pull requests after each run |  |
| `--json` | Emit the summary as JSON |  |
| `--list` | List the repositories in the workspace manifest without running a prompt |  |
| `--manifest <FILE>` | Repository manifest (defaults to .tippletree/repos.toml in the workspace) |  |

## `tipple completions`

Generate shell completions

| Flag | Description | Default |
| --- | --- | --- |
| `<SHELL>` | Target shell One of `bash`, `elvish`, `fish`, `powershell`, `zsh`. |  |

## `tipple man`

Print or install man pages for tipple and its subcommands

| Flag | Description | Default |
| --- | --- | --- |
| `<COMMAND>` | Command path, e.g. `run` or `sessions export` (omit for tipple) |  |
| `--dir <DIR>` | Write every man page into this directory as NAME.1 files |  |
| `--list` | List the names of every available man page |  |

