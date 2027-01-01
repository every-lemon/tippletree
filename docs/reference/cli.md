# Generated CLI reference

Generated from the `tipple` command tree by `tipple docs generate`. Do not edit this
file by hand; rerun `tipple docs generate` after adding or changing a command or flag.

## Global options

| Flag | Description | Default |
| --- | --- | --- |
| `--agent <AGENT>` | Agent to run as: general, plan, explore, or a custom agent name |  |
| `--demo` | Use the offline scripted provider (same as TIPPLETREE_DEMO=1) |  |
| `--theme <THEME>` | Colour theme for the TUI: tippletree, dark, light, high-contrast, forest, sunset, or a custom theme from `tipple themes list` |  |
| `--cwd <CWD>` | Working directory for the TUI workspace |  |
| `-i, --interactive` | Start the line-based interactive chat |  |
| `--log-level <LEVEL>` | File logging level: error, warn, info, debug, or off (default off) |  |
| `--profile <NAME>` | Use a named config profile for this run (overrides project and config selection; `none` disables) |  |

## `tipple init`

Initialize project or global TippleTree files

| Flag | Description | Default |
| --- | --- | --- |
| `<PATH>` | Project directory to initialize | `.` |
| `--global` | Initialize global configuration instead of a project |  |
| `--force` | Overwrite existing template files |  |

## `tipple run`

Run a prompt in one shot

| Flag | Description | Default |
| --- | --- | --- |
| `<PROMPT>` | Prompt to send |  |
| `-m, --model <MODEL>` | Model to use |  |
| `--provider <PROVIDER>` | Provider to use |  |
| `--cwd <CWD>` | Working directory for tools |  |
| `--max-turns <MAX_TURNS>` | Maximum agent turns |  |
| `--subagent <AGENT>` | Run as a subagent agent type (built-in or custom) |  |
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

## `tipple models`

List available models

| Flag | Description | Default |
| --- | --- | --- |
| `<PROVIDER>` | Only list models for this provider, or `roles` for the role table |  |
| `--roles` | Show the configured model role table |  |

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

### `tipple sessions list`

List saved sessions, optionally only live ones

| Flag | Description | Default |
| --- | --- | --- |
| `--live` | Only show sessions currently hosted by a running server |  |

### `tipple sessions export`

Export a session as JSON or markdown

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Session id |  |
| `--format <FORMAT>` | Output format: json, md, or html | `md` |
| `-o, --output <OUTPUT>` | Write to a file instead of stdout |  |

### `tipple sessions import`

Import a session exported as JSON

| Flag | Description | Default |
| --- | --- | --- |
| `<FILE>` | Path to an exported JSON file |  |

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

### `tipple sessions reindex`

Rebuild the session search index

### `tipple sessions prune`

Delete sessions older than a number of days

| Flag | Description | Default |
| --- | --- | --- |
| `--older-than <OLDER_THAN>` | Remove sessions not updated in this many days |  |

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

## `tipple usage`

Show usage totals by day, model, and provider

| Flag | Description | Default |
| --- | --- | --- |
| `--days <DAYS>` | Days to include in the daily breakdown | `7` |
| `--json` | Emit usage totals as JSON |  |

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

## `tipple update`

Check for and apply updates

| Flag | Description | Default |
| --- | --- | --- |
| `--check` | Only check for a newer release |  |

## `tipple config`

Show, validate, migrate, or set configuration

### `tipple config show`

Print the effective config as redacted TOML

### `tipple config validate`

Validate config values and print issues with key paths

### `tipple config migrate`

Upgrade config to the current schema version

### `tipple config set`

Set a scalar config key with validation

| Flag | Description | Default |
| --- | --- | --- |
| `<KEY>` | Config key, e.g. general.model or budget.daily_usd |  |
| `<VALUE>` | New value |  |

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

## `tipple agent`

List or show built-in and user-defined agents

### `tipple agent list`

List built-in and user-defined agents

### `tipple agent show`

Show one agent's metadata and prompt

| Flag | Description | Default |
| --- | --- | --- |
| `<NAME>` | Agent name |  |

## `tipple doctor`

Diagnose the installation and environment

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

## `tipple search`

Search code semantically with a local index

| Flag | Description | Default |
| --- | --- | --- |
| `<QUERY>` | Query text |  |
| `--semantic` | Use the local semantic index (embedding or offline token ranking) |  |
| `--rebuild` | Rebuild the semantic index from scratch |  |
| `--cwd <CWD>` | Directory to search (defaults to the working directory) |  |
| `--limit <LIMIT>` | Maximum number of results |  |
| `--json` | Emit results as JSON |  |

## `tipple themes`

List built-in and custom themes

### `tipple themes list`

List built-in and custom themes

## `tipple git`

Run git commands in the workspace

| Flag | Description | Default |
| --- | --- | --- |
| `<ARGS>` | Arguments passed to git |  |

## `tipple jobs`

List, show, attach to, or kill background jobs

### `tipple jobs list`

List background jobs

### `tipple jobs show`

Show one job's details and output tail

| Flag | Description | Default |
| --- | --- | --- |
| `<ID>` | Job id |  |
| `--tail <TAIL>` | Output lines to show | `30` |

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

## `tipple docs`

Generate the reference docs and check them for drift

### `tipple docs generate`

Write the generated reference docs into the docs directory

| Flag | Description | Default |
| --- | --- | --- |
| `--dir <DIR>` | Documentation directory to write into | `docs` |

### `tipple docs check`

Report stale reference docs, broken links, and undocumented or unknown commands

| Flag | Description | Default |
| --- | --- | --- |
| `--dir <DIR>` | Documentation directory to check | `docs` |
| `--json` | Emit the report as JSON |  |

### `tipple docs list`

List the generated reference documents

## `tipple completions`

Generate shell completions

| Flag | Description | Default |
| --- | --- | --- |
| `<SHELL>` | Target shell One of `bash`, `elvish`, `fish`, `powershell`, `zsh`. |  |

